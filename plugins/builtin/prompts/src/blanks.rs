//! 提示词里要填的几处：`{{语言}}`，带默认值的 `{{语言=中文}}`。`\{{` 是原样的 `{{`；`${{ … }}` 是 GitHub
//! Actions 的，也不算。

/// 最多几处：Kuai 的表单一次放得下这么多格
pub const MOST: usize = 20;

/// 拆开的一段。
enum Piece<'a> {
    /// 照原样的
    Text(&'a str),
    /// `\{{`
    Escaped,
    /// 要填的一处；`whole` 是它原来的写法
    Blank {
        whole: &'a str,
        name: &'a str,
        value: &'a str,
    },
}

fn pieces(text: &str) -> Vec<Piece<'_>> {
    let (mut all, mut plain, mut at) = (Vec::new(), 0, 0);
    while let Some(found) = text[at..].find("{{") {
        let open = at + found;
        let (start, end, piece) = match (&text[..open], blank(&text[open..])) {
            (before, _) if open > plain && before.ends_with('\\') => {
                (open - 1, open + 2, Piece::Escaped)
            }
            (before, Some((name, value, size))) if !before.ends_with('$') => {
                let whole = &text[open..open + size];
                (open, open + size, Piece::Blank { whole, name, value })
            }
            // 差一个字再看：`{{{甲}}}` 里面的那两个是
            _ => {
                at = open + 1;
                continue;
            }
        };
        all.push(Piece::Text(&text[plain..start]));
        all.push(piece);
        (plain, at) = (end, end);
    }
    all.push(Piece::Text(&text[plain..]));
    all
}

/// 开头是一处要填的，回名称、默认值、多少个字节。名称不能是空的，名称和默认值都写在一行里。
fn blank(text: &str) -> Option<(&str, &str, usize)> {
    let inner = &text[2..];
    let inner = &inner[..inner.find(['{', '}'])?];
    if !text[2 + inner.len()..].starts_with("}}") {
        return None;
    }
    let (name, value) = inner.split_once('=').unwrap_or((inner, ""));
    let (name, value) = (name.trim(), value.trim());
    let one_line = !name.contains('\n') && !value.contains('\n');
    (one_line && !name.is_empty()).then_some((name, value, inner.len() + 4))
}

/// 要填的几处（名称、默认值），先出现的在前；同名的填一次。
pub fn blanks(text: &str) -> Vec<(&str, &str)> {
    let mut found: Vec<(&str, &str)> = Vec::new();
    for piece in pieces(text) {
        let Piece::Blank { name, value, .. } = piece else {
            continue;
        };
        match found.iter_mut().find(|(one, _)| *one == name) {
            // 头一处没写默认值的，用后面写了的
            Some((_, was)) if was.is_empty() => *was = value,
            Some(_) => {}
            None => found.push((name, value)),
        }
    }
    found
}

/// 填好了的样子。
pub fn fill<'a>(text: &str, value: impl Fn(&str) -> &'a str) -> String {
    let put = |piece: &Piece| match piece {
        Piece::Text(text) => text.to_string(),
        Piece::Escaped => "{{".to_string(),
        Piece::Blank { name, .. } => value(name).to_string(),
    };
    pieces(text).iter().map(put).collect()
}

/// 一段现成的文字存成提示词：里面的 `{{…}}` 是它自己的，不是要填的。
pub fn literal(text: &str) -> String {
    let put = |piece: &Piece| match piece {
        Piece::Text(text) => text.to_string(),
        Piece::Escaped => "\\{{".to_string(),
        Piece::Blank { whole, .. } => format!("\\{whole}"),
    };
    pieces(text).iter().map(put).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 要填的几处() {
        let text = "用 {{ 语言 = 中文 }} 写 {{什么}}，{{语言}}，{{}} {{a\nb}}";
        assert_eq!(blanks(text), [("语言", "中文"), ("什么", "")]);
        // 填的里面有 $& 也照原样
        let put = |name: &str| if name == "语言" { "$&" } else { "说明" };
        assert_eq!(fill(text, put), "用 $& 写 说明，$&，{{}} {{a\nb}}");
        assert_eq!(blanks("没有要填的"), []);
        // 别的语法里的、写明原样的不算
        let odd = "run: ${{ secrets.TOKEN }} \\{{ name }} {{谁}}";
        assert_eq!(blanks(odd), [("谁", "")]);
        assert_eq!(
            fill(odd, |_| "\\{{我}}"),
            "run: ${{ secrets.TOKEN }} {{ name }} \\{{我}}"
        );
        let odd = "<p>{{ user.name }}</p> \\{{a}} ${{ b }} {{c=1}}";
        assert_eq!(blanks(&literal(odd)), []);
        let odd = "<p>{{ user.name }}</p> ${{ b }} {{c=1}}";
        assert_eq!(fill(&literal(odd), |_| ""), odd);
    }

    #[test]
    fn 边上的几种写法() {
        // 后面的写了默认值；大括号多一层的、连着的；空名称、默认值里换行的不算
        assert_eq!(blanks("{{a}}{{a=1}}{{a=2}}"), [("a", "1")]);
        assert_eq!(fill("{{{a}}}{{b}}", |_| "x"), "{x}x");
        for none in [
            "{{ }}",
            "{{=1}}",
            "{{a=1\n2}}",
            "{{a}",
            "{{a{b}}",
            "\\{{a}}",
            "{{",
        ] {
            assert_eq!(blanks(none), [], "{none}");
        }
        assert_eq!(blanks("{{\n a = x=y \n}}"), [("a", "x=y")]);
        assert_eq!(blanks("${{{a}}"), [("a", "")]);
        assert_eq!(fill("\\\\{{a}} \\{{{b}}", |_| "x"), "\\{{a}} {{{b}}");
    }
}
