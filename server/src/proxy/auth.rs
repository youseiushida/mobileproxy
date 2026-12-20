//! 利用者の確認と、ユーザー名に書かれた回線の読み取り。

use std::collections::BTreeMap;

/// `<利用者>-line-<回線>` の区切り。
pub const LINE_MARK: &str = "-line-";

pub struct Users(pub BTreeMap<String, String>);

impl Users {
    /// 正しければ、使う回線の名前を返す。
    pub fn authorize<'a>(&self, username: &'a str, password: &str) -> Option<&'a str> {
        let (user, line) = username.split_once(LINE_MARK)?;
        let known = self.0.get(user);
        // いない利用者でも同じだけ比較し、答えるまでの時間で見分けられないようにする
        let matches = same_secret(known.map_or("", String::as_str), password);
        (known.is_some() && matches).then_some(line)
    }

    /// `Proxy-Authorization: Basic …` の値を読む。
    pub fn authorize_basic(&self, header: &str) -> Option<String> {
        let (scheme, token) = header.split_once(' ')?;
        if !scheme.eq_ignore_ascii_case("basic") {
            return None;
        }
        let text = String::from_utf8(decode_base64(token.trim())?).ok()?;
        let (username, password) = text.split_once(':')?;
        self.authorize(username, password).map(Into::into)
    }
}

/// 途中で打ち切らずに比較する。何文字目まで合っていたかを、時間から推測させない。
pub fn same_secret(a: &str, b: &str) -> bool {
    let (a, b) = (a.as_bytes(), b.as_bytes());
    let mut difference = u8::from(a.len() != b.len());
    for (i, byte) in b.iter().enumerate() {
        difference |= byte ^ a.get(i).copied().unwrap_or(0);
    }
    std::hint::black_box(difference) == 0
}

fn decode_base64(text: &str) -> Option<Vec<u8>> {
    let text = text.trim_end_matches('=');
    let mut out = Vec::with_capacity(text.len() * 3 / 4);
    let (mut bits, mut count) = (0u32, 0);
    for c in text.bytes() {
        let value = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return None,
        };
        bits = bits << 6 | u32::from(value);
        count += 6;
        if count >= 8 {
            count -= 8;
            out.push((bits >> count) as u8);
            bits &= (1 << count) - 1;
        }
    }
    (count < 6).then_some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 利用者と回線を読む() {
        let users = Users([("alice".to_string(), "pass:word".to_string())].into());
        assert_eq!(users.authorize("alice-line-povo", "pass:word"), Some("povo"));
        // alice-line-povo:pass:word
        assert_eq!(users.authorize_basic("Basic YWxpY2UtbGluZS1wb3ZvOnBhc3M6d29yZA=="), Some("povo".into()));
        for (user, password) in [("alice-line-povo", "pass:wor"), ("alice-line-povo", ""), ("bob-line-povo", ""), ("alice", "pass:word")] {
            assert_eq!(users.authorize(user, password), None);
        }
        for bad in ["", "Basic", "Basic !!!", "Bearer YWxpY2U6eA==", "Basic YWxpY2U="] {
            assert_eq!(users.authorize_basic(bad), None);
        }
    }

    #[test]
    fn base64を読む() {
        for (text, want) in [("", &b""[..]), ("Zg==", b"f"), ("Zm8=", b"fo"), ("Zm9v", b"foo"), ("Zm9vYg==", b"foob"), ("/+8=", b"\xff\xef")] {
            assert_eq!(decode_base64(text).as_deref(), Some(want));
        }
        assert_eq!(decode_base64("A"), None);
    }
}
