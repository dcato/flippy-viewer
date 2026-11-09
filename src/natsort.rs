//! ファイル名の自然順比較（"page2.jpg" < "page10.jpg"）。依存クレートなし。

use std::cmp::Ordering;

/// 数字の連続部分を数値として比較し、それ以外は大文字小文字を無視して比較する。
pub fn natural_cmp(a: &str, b: &str) -> Ordering {
    let (mut ai, mut bi) = (a.chars().peekable(), b.chars().peekable());
    loop {
        match (ai.peek().copied(), bi.peek().copied()) {
            (None, None) => return a.cmp(b), // 完全一致に見える場合も決定的な順序にする
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(ca), Some(cb)) if ca.is_ascii_digit() && cb.is_ascii_digit() => {
                let na = take_digits(&mut ai);
                let nb = take_digits(&mut bi);
                let ta = na.trim_start_matches('0');
                let tb = nb.trim_start_matches('0');
                let ord = ta
                    .len()
                    .cmp(&tb.len())
                    .then_with(|| ta.cmp(tb))
                    .then_with(|| na.len().cmp(&nb.len()));
                if ord != Ordering::Equal {
                    return ord;
                }
            }
            (Some(ca), Some(cb)) => {
                let ord = ca.to_lowercase().cmp(cb.to_lowercase());
                if ord != Ordering::Equal {
                    return ord;
                }
                ai.next();
                bi.next();
            }
        }
    }
}

fn take_digits(it: &mut std::iter::Peekable<std::str::Chars<'_>>) -> String {
    let mut s = String::new();
    while let Some(&c) = it.peek() {
        if c.is_ascii_digit() {
            s.push(c);
            it.next();
        } else {
            break;
        }
    }
    s
}

#[cfg(test)]
mod tests {
    use super::natural_cmp;
    use std::cmp::Ordering::*;

    #[test]
    fn numbers_compare_numerically() {
        assert_eq!(natural_cmp("p2.jpg", "p10.jpg"), Less);
        assert_eq!(natural_cmp("p10.jpg", "p2.jpg"), Greater);
        assert_eq!(natural_cmp("001.png", "2.png"), Less);
    }

    #[test]
    fn case_insensitive() {
        assert_eq!(natural_cmp("A.jpg", "b.jpg"), Less);
        assert_eq!(natural_cmp("a.jpg", "B.jpg"), Less);
    }

    #[test]
    fn sorts_list() {
        let mut v = vec!["10.jpg", "1.jpg", "02.jpg", "cover.jpg", "2.jpg"];
        v.sort_by(|a, b| natural_cmp(a, b));
        assert_eq!(v, ["1.jpg", "2.jpg", "02.jpg", "10.jpg", "cover.jpg"]);
    }
}
