use std::rc::Rc;

// The interpreter mirrors the pure text operations exposed by runtime/host.c.
pub(super) fn evaluate(symbol: &str, input: &str) -> Result<Option<Rc<str>>, &'static str> {
    let Some(operation) = symbol.strip_prefix(crate::ir::HOST_TEXT_PREFIX) else {
        return Ok(None);
    };
    let input = input.as_bytes();
    let result = match operation {
        "before" | "after" | "starts" | "ends" => {
            let (needle, text) = split_sized(input)?;
            let result = match operation {
                "starts" => flag(text.starts_with(needle)),
                "ends" => flag(text.ends_with(needle)),
                _ => match (find(text, needle), operation) {
                    (Some(index), "before") => &text[..index],
                    (Some(index), _) => &text[index + needle.len()..],
                    (None, "before") => text,
                    (None, _) => b"",
                },
            };
            std::str::from_utf8(result)
                .map_err(|_| "invalid text returned by C")?
                .into()
        }
        "slice" => {
            let (from, rest) = split_offset(input)?;
            let (to, text) = split_offset(rest)?;
            std::str::from_utf8(text)
                .ok()
                .and_then(|text| text.get(from..to))
                .ok_or("invalid UTF-8 slice bounds")?
                .into()
        }
        "find_ascii" => {
            let (from, rest) = split_offset(input)?;
            let (needles, text) = split_sized(rest)?;
            search(text, from, |byte| {
                byte.is_ascii() && needles.contains(&byte)
            })?
        }
        "find_ascii_control" => {
            let (from, text) = split_offset(input)?;
            search(text, from, |byte| byte.is_ascii_control())?
        }
        "ascii_byte" => {
            let byte = u8::try_from(integer(input)?)
                .ok()
                .filter(u8::is_ascii)
                .ok_or("invalid ASCII byte")?;
            char::from(byte).to_string().into()
        }
        _ => return Ok(None),
    };
    Ok(Some(result))
}

fn flag(value: bool) -> &'static [u8] {
    if value { b"1" } else { b"0" }
}

fn integer(input: &[u8]) -> Result<i64, &'static str> {
    std::str::from_utf8(input)
        .ok()
        .and_then(|text| text.parse().ok())
        .ok_or("invalid integer argument")
}

fn split_offset(input: &[u8]) -> Result<(usize, &[u8]), &'static str> {
    let index = input
        .iter()
        .position(|byte| *byte == 0)
        .ok_or("missing host argument separator")?;
    Ok((integer(&input[..index])? as usize, &input[index + 1..]))
}

fn split_sized(input: &[u8]) -> Result<(&[u8], &[u8]), &'static str> {
    let (size, rest) = split_offset(input)?;
    rest.split_at_checked(size)
        .ok_or("invalid length-prefixed text")
}

fn find(text: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() {
        return Some(0);
    }
    text.windows(needle.len()).position(|part| part == needle)
}

fn search(
    text: &[u8],
    from: usize,
    matches: impl FnMut(u8) -> bool,
) -> Result<Rc<str>, &'static str> {
    let tail = text.get(from..).ok_or("invalid search offset")?;
    let found = tail.iter().copied().position(matches);
    Ok(found
        .map_or(text.len(), |index| from + index)
        .to_string()
        .into())
}
