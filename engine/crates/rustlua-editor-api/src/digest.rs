//! M92-08：插件包完整性（SHA-256 / HMAC-SHA256 / 目录指纹）。
//!
//! 这是**审计链的底座**：插件包目录 → 规范化清单 → 摘要；清单载荷 + 本地信任密钥
//! → 签名。实现不引入第三方密码学 crate（`rustlua-editor-api` 是叶子 crate，见
//! `lib.rs` 顶部），只做两件可复核的事：
//!
//! - **目录指纹**（[`digest_package`]）：逐文件排序、换行归一、拼清单再哈希。同一份
//!   Git 检出在 Windows（CRLF）与 Linux（LF）上得到同一个指纹——否则「本机签名、
//!   CI 复核」这条链只在同一台机器上成立。
//! - **签名载荷**（[`signature_payload`]）：id/version/ABI/revision/包指纹五件事，
//!   少签一件事就多一个可替换面。
//!
//! 取舍写清楚：v1 的签名是 **HMAC + 本地信任密钥**，证明「这份包与仓库里登记的
//! 摘要/密钥匹配」，不证明发布者身份；公钥签名（Ed25519）与证书链是 v3 的决策门。

use std::fmt;
use std::fs;
use std::io;
use std::path::Path;

use serde::{Deserialize, Serialize};

/// SHA-256 轮常量（FIPS 180-4）。
const SHA256_K: [u32; 64] = [
    0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
    0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
    0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
    0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
    0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
    0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
    0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
    0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
];

const SHA256_H0: [u32; 8] = [
    0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19,
];

/// 一次性 SHA-256。消息长度按字节计（不是字符）。
#[must_use]
pub fn sha256(bytes: &[u8]) -> [u8; 32] {
    let mut state = SHA256_H0;
    let bit_len = (bytes.len() as u64).wrapping_mul(8);

    // 填充：0x80 + 若干 0x00 + 64 位大端位长。
    let mut padded = Vec::with_capacity(bytes.len() + 72);
    padded.extend_from_slice(bytes);
    padded.push(0x80);
    while padded.len() % 64 != 56 {
        padded.push(0);
    }
    padded.extend_from_slice(&bit_len.to_be_bytes());

    for block in padded.chunks_exact(64) {
        let mut schedule = [0u32; 64];
        for (index, chunk) in block.chunks_exact(4).enumerate() {
            schedule[index] = u32::from_be_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]);
        }
        for index in 16..64 {
            let s0 = schedule[index - 15].rotate_right(7)
                ^ schedule[index - 15].rotate_right(18)
                ^ (schedule[index - 15] >> 3);
            let s1 = schedule[index - 2].rotate_right(17)
                ^ schedule[index - 2].rotate_right(19)
                ^ (schedule[index - 2] >> 10);
            schedule[index] = schedule[index - 16]
                .wrapping_add(s0)
                .wrapping_add(schedule[index - 7])
                .wrapping_add(s1);
        }

        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut h] = state;
        for index in 0..64 {
            let big_s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let choice = (e & f) ^ ((!e) & g);
            let temp1 = h
                .wrapping_add(big_s1)
                .wrapping_add(choice)
                .wrapping_add(SHA256_K[index])
                .wrapping_add(schedule[index]);
            let big_s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let majority = (a & b) ^ (a & c) ^ (b & c);
            let temp2 = big_s0.wrapping_add(majority);

            h = g;
            g = f;
            f = e;
            e = d.wrapping_add(temp1);
            d = c;
            c = b;
            b = a;
            a = temp1.wrapping_add(temp2);
        }
        state[0] = state[0].wrapping_add(a);
        state[1] = state[1].wrapping_add(b);
        state[2] = state[2].wrapping_add(c);
        state[3] = state[3].wrapping_add(d);
        state[4] = state[4].wrapping_add(e);
        state[5] = state[5].wrapping_add(f);
        state[6] = state[6].wrapping_add(g);
        state[7] = state[7].wrapping_add(h);
    }

    let mut output = [0u8; 32];
    for (index, word) in state.iter().enumerate() {
        output[index * 4..index * 4 + 4].copy_from_slice(&word.to_be_bytes());
    }
    output
}

#[must_use]
pub fn sha256_hex(bytes: &[u8]) -> String {
    to_hex(&sha256(bytes))
}

/// HMAC-SHA256（RFC 2104）。`key` 超过块长（64 字节）时先哈希，与标准一致。
#[must_use]
pub fn hmac_sha256(key: &[u8], message: &[u8]) -> [u8; 32] {
    const BLOCK: usize = 64;
    let mut key_block = [0u8; BLOCK];
    if key.len() > BLOCK {
        key_block[..32].copy_from_slice(&sha256(key));
    } else {
        key_block[..key.len()].copy_from_slice(key);
    }

    let mut inner_pad = [0x36u8; BLOCK];
    let mut outer_pad = [0x5cu8; BLOCK];
    for index in 0..BLOCK {
        inner_pad[index] ^= key_block[index];
        outer_pad[index] ^= key_block[index];
    }

    let mut inner_input = Vec::with_capacity(BLOCK + message.len());
    inner_input.extend_from_slice(&inner_pad);
    inner_input.extend_from_slice(message);
    let inner = sha256(&inner_input);

    let mut outer_input = Vec::with_capacity(BLOCK + 32);
    outer_input.extend_from_slice(&outer_pad);
    outer_input.extend_from_slice(&inner);
    sha256(&outer_input)
}

#[must_use]
pub fn hmac_sha256_hex(key: &[u8], message: &[u8]) -> String {
    to_hex(&hmac_sha256(key, message))
}

/// 小写十六进制（`Digest` 的序列化形态、Node 侧对账的形态都认这个）。
#[must_use]
pub fn to_hex(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut text = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        text.push(char::from(HEX[usize::from(byte >> 4)]));
        text.push(char::from(HEX[usize::from(byte & 0x0f)]));
    }
    text
}

/// 解析小写/大写十六进制；长度必须是偶数。
#[must_use]
pub fn from_hex(text: &str) -> Option<Vec<u8>> {
    if !text.len().is_multiple_of(2) {
        return None;
    }
    let bytes = text.as_bytes();
    let mut output = Vec::with_capacity(bytes.len() / 2);
    for pair in bytes.chunks_exact(2) {
        let high = hex_digit(pair[0])?;
        let low = hex_digit(pair[1])?;
        output.push((high << 4) | low);
    }
    Some(output)
}

fn hex_digit(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

/// 32 字节内容摘要。序列化形态是 64 个十六进制字符——JSON 里人与机器都读得懂，
/// 也不会因为「数组还是字符串」在 Node/Rust 两侧对不上。
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct Digest([u8; 32]);

impl Digest {
    #[must_use]
    pub fn of(bytes: &[u8]) -> Self {
        Self(sha256(bytes))
    }

    /// 解析 64 位十六进制（大小写都接受）。
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        let trimmed = text.trim();
        let bytes = from_hex(trimmed)?;
        let array: [u8; 32] = bytes.try_into().ok()?;
        Some(Self(array))
    }

    #[must_use]
    pub fn to_hex(self) -> String {
        to_hex(&self.0)
    }

    /// 诊断页/日志里的短形态（前 12 个字符）。
    #[must_use]
    pub fn short(self) -> String {
        self.to_hex().chars().take(12).collect()
    }

    #[must_use]
    pub fn bytes(self) -> [u8; 32] {
        self.0
    }
}

impl fmt::Display for Digest {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.to_hex())
    }
}

impl std::str::FromStr for Digest {
    type Err = String;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        Self::parse(text).ok_or_else(|| format!("digest {text:?} is not 64 hexadecimal characters"))
    }
}

impl TryFrom<String> for Digest {
    type Error = String;

    fn try_from(text: String) -> Result<Self, Self::Error> {
        Self::parse(&text)
            .ok_or_else(|| format!("digest {text:?} is not 64 hexadecimal characters"))
    }
}

impl From<Digest> for String {
    fn from(digest: Digest) -> Self {
        digest.to_hex()
    }
}

/// 目录指纹：排序后的 `相对路径\n文件摘要\n` 清单再做一次 SHA-256。
///
/// 归一化与排除规则（Node 侧 `scripts/verify/check-plugin-registry.mjs` 必须逐条一致）：
///
/// - 路径一律用 `/` 分隔，按字节序排序；
/// - 文件内容把 CRLF 与孤立 CR 归一成 LF 再哈希（跨平台同一指纹）；
/// - 跳过 `target/`、`.git/`、`node_modules/`、`.temp/` 与 `*.tmp`/`*.bak`；
/// - 符号链接跳过（不跟随，避免环和跨根读取）。
pub fn digest_package(root: &Path) -> io::Result<Digest> {
    let mut files: Vec<(String, Vec<u8>)> = Vec::new();
    collect_package_files(root, root, &mut files)?;
    files.sort_by(|left, right| left.0.cmp(&right.0));

    let mut listing = String::new();
    for (relative, bytes) in files {
        listing.push_str(&relative);
        listing.push('\n');
        listing.push_str(&sha256_hex(&normalize_newlines(&bytes)));
        listing.push('\n');
    }
    Ok(Digest::of(listing.as_bytes()))
}

/// 签名载荷：五件事按固定顺序、换行分隔。少一项就多一个可替换面。
#[must_use]
pub fn signature_payload(
    id: &str,
    version: &str,
    abi_version: u32,
    revision: u32,
    package: Digest,
) -> String {
    format!("rustlua-plugin-manifest-v1\n{id}\n{version}\n{abi_version}\n{revision}\n{package}\n")
}

fn collect_package_files(
    root: &Path,
    directory: &Path,
    output: &mut Vec<(String, Vec<u8>)>,
) -> io::Result<()> {
    let mut entries: Vec<fs::DirEntry> = fs::read_dir(directory)?.collect::<Result<_, _>>()?;
    entries.sort_by_key(fs::DirEntry::file_name);
    for entry in entries {
        let path = entry.path();
        let metadata = fs::symlink_metadata(&path)?;
        if metadata.file_type().is_symlink() {
            continue;
        }
        if metadata.is_dir() {
            if is_excluded_directory(&entry.file_name().to_string_lossy()) {
                continue;
            }
            collect_package_files(root, &path, output)?;
            continue;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        if is_excluded_file(&name) {
            continue;
        }
        let relative = path
            .strip_prefix(root)
            .unwrap_or(&path)
            .components()
            .map(|component| component.as_os_str().to_string_lossy().into_owned())
            .collect::<Vec<_>>()
            .join("/");
        output.push((relative, fs::read(&path)?));
    }
    Ok(())
}

fn is_excluded_directory(name: &str) -> bool {
    matches!(name, "target" | ".git" | "node_modules" | ".temp")
}

fn is_excluded_file(name: &str) -> bool {
    name.ends_with(".tmp") || name.ends_with(".bak") || name == ".DS_Store"
}

/// CRLF / 孤立 CR → LF。只改换行，不改其它字节（二进制文件不在插件包里，但仍保持一致）。
#[must_use]
fn normalize_newlines(bytes: &[u8]) -> Vec<u8> {
    let mut output = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'\r' {
            output.push(b'\n');
            if index + 1 < bytes.len() && bytes[index + 1] == b'\n' {
                index += 1;
            }
        } else {
            output.push(bytes[index]);
        }
        index += 1;
    }
    output
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn temp_dir(tag: &str) -> PathBuf {
        let path = std::env::temp_dir().join(format!(
            "rustlua-plugin-digest-{tag}-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap();
        path
    }

    #[test]
    fn sha256_matches_known_vectors() {
        assert_eq!(
            sha256_hex(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(
            sha256_hex(b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq"),
            "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1"
        );
        // 一百万个 'a'（跨大量块，验证长度字段按 64 位大端写入）。
        assert_eq!(
            sha256_hex(&[b'a'; 1_000_000]),
            "cdc76e5c9914fb9281a1c7e284d73e67f1809a48a497200e046d39ccc7112cd0"
        );
    }

    #[test]
    fn hmac_matches_rfc4231_vectors() {
        let key = [0x0bu8; 20];
        assert_eq!(
            hmac_sha256_hex(&key, b"Hi There"),
            "b0344c61d8db38535ca8afceaf0bf12b881dc200c9833da726e9376c2e32cff7"
        );
        assert_eq!(
            hmac_sha256_hex(b"Jefe", b"what do ya want for nothing?"),
            "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843"
        );
        // 超过块长的 key 先哈希：128 字节的 0xaa。
        assert_eq!(
            hmac_sha256_hex(
                &[0xaau8; 131],
                b"Test Using Larger Than Block-Size Key - Hash Key First"
            ),
            "60e431591ee0b67f0d8a26aacbf5b77f8e0bc6213728c5140546040f0ee37f54"
        );
    }

    #[test]
    fn digest_parses_and_round_trips_hex() {
        let digest = Digest::of(b"plugin");
        let text = digest.to_hex();
        assert_eq!(text.len(), 64);
        assert_eq!(Digest::parse(&text), Some(digest));
        assert_eq!(Digest::parse(&text.to_uppercase()), Some(digest));
        assert_eq!(Digest::parse("not-a-digest"), None);
        assert_eq!(digest.short().len(), 12);
    }

    #[test]
    fn package_digest_is_stable_across_line_endings_and_ignores_target() {
        let root = temp_dir("stable");
        let plugin = root.join("plugin");
        fs::create_dir_all(plugin.join("src")).unwrap();
        fs::write(plugin.join("src").join("lib.rs"), b"fn a() {}\n").unwrap();
        fs::write(
            plugin.join("plugin.toml"),
            b"id = \"demo\"\nversion = \"1.0.0\"\n",
        )
        .unwrap();

        let first = digest_package(&plugin).unwrap();

        // CRLF 检出必须得到同一个指纹。
        fs::write(plugin.join("src").join("lib.rs"), b"fn a() {}\r\n").unwrap();
        fs::write(
            plugin.join("plugin.toml"),
            b"id = \"demo\"\r\nversion = \"1.0.0\"\r\n",
        )
        .unwrap();
        assert_eq!(digest_package(&plugin).unwrap(), first);

        // target/ 与 *.tmp 不进指纹。
        fs::create_dir_all(plugin.join("target")).unwrap();
        fs::write(plugin.join("target").join("junk"), b"junk").unwrap();
        fs::write(plugin.join("stale.tmp"), b"stale").unwrap();
        assert_eq!(digest_package(&plugin).unwrap(), first);

        // 内容真的变了，指纹必须变。
        fs::write(plugin.join("src").join("lib.rs"), b"fn a() {}\nfn b() {}\n").unwrap();
        assert_ne!(digest_package(&plugin).unwrap(), first);

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn signature_payload_pins_every_revisable_field() {
        let package = Digest::of(b"pkg");
        let base = signature_payload("demo", "1.0.0", 2, 0, package);
        assert_eq!(
            base,
            format!("rustlua-plugin-manifest-v1\ndemo\n1.0.0\n2\n0\n{package}\n")
        );
        assert_ne!(base, signature_payload("demo", "1.0.1", 2, 0, package));
        assert_ne!(base, signature_payload("demo", "1.0.0", 3, 0, package));
        assert_ne!(base, signature_payload("demo", "1.0.0", 2, 1, package));
        assert_ne!(
            base,
            signature_payload("demo", "1.0.0", 2, 0, Digest::of(b"other"))
        );
    }
}
