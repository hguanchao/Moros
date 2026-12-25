//! 跨输入块的 UTF-8 解码缓冲：read 块边界切开多字节字符时，留到下一字节块补齐，不产生替换符。

#[derive(Default)]
pub struct Utf8Carry {
    tail: Vec<u8>,
}

impl Utf8Carry {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn feed(&mut self, bytes: &[u8]) -> String {
        let mut data = std::mem::take(&mut self.tail);
        data.extend_from_slice(bytes);
        let mut out = String::with_capacity(data.len());
        let mut pos = 0;
        while pos < data.len() {
            match std::str::from_utf8(&data[pos..]) {
                Ok(valid) => {
                    out.push_str(valid);
                    break;
                }
                Err(error) => {
                    let valid_end = pos + error.valid_up_to();
                    // SAFETY: valid_up_to 保证这段前缀是合法 UTF-8。
                    if let Ok(valid) = std::str::from_utf8(&data[pos..valid_end]) {
                        out.push_str(valid);
                    }
                    if error.error_len().is_none() {
                        self.tail.extend_from_slice(&data[valid_end..]);
                        break;
                    }
                    pos = valid_end + error.error_len().unwrap_or(1);
                }
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::Utf8Carry;

    #[test]
    fn split_multibyte_utf8_across_chunks_is_reassembled() {
        let mut carry = Utf8Carry::new();
        let s = "中文你好🙂".as_bytes();
        for byte in &s[..s.len() - 1] {
            let out = carry.feed(&[*byte]);
            assert!(
                out.chars()
                    .all(|c| c == '中' || c == '文' || c == '你' || c == '好')
            );
        }
        assert_eq!(carry.feed(&s[s.len() - 1..]), "🙂");
    }

    #[test]
    fn split_kitty_escape_and_paste_utf8_stay_intact() {
        let mut carry = Utf8Carry::new();
        let raw = "\x1b[27u粘贴\r";
        let b = raw.as_bytes();
        let mut out = String::new();
        for byte in b {
            out.push_str(&carry.feed(&[*byte]));
        }
        assert_eq!(out, raw);
    }
}
