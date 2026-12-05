use super::*;
use std::collections::BTreeMap;
use std::fmt::Write;

/// A resolved variable type and its half-open UTF-8 byte range in the source.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HoverInfo {
    pub start: usize,
    pub end: usize,
    pub ty: String,
}

#[derive(Default)]
pub(super) struct Collector {
    pub(super) calls: Vec<(ast::Span, usize)>,
    types: BTreeMap<(usize, usize), Option<String>>,
}

impl Collector {
    pub(super) fn record(&mut self, source: &str, span: ast::Span, name: &str, ty: &Type) {
        let Some(spelling) = source.get(span.start..span.end) else {
            return;
        };
        // A grouped name keeps its enclosing expression span. Lowering can also
        // synthesize references whose spans belong to an entire closure literal.
        let inner = spelling.trim_start_matches(|c: char| c == '(' || c.is_whitespace());
        let start = span.start + spelling.len() - inner.len();
        let inner = inner.trim_end_matches(|c: char| c == ')' || c.is_whitespace());
        if inner != without_module_prefix(name) {
            return;
        }
        let ty = source_type_name(ty);
        self.types
            .entry((start, start + inner.len()))
            .and_modify(|old| {
                if old.as_ref() != Some(&ty) {
                    *old = None;
                }
            })
            .or_insert(Some(ty));
    }

    pub(super) fn append(self, hovers: &mut Vec<HoverInfo>) {
        hovers.extend(
            self.types
                .into_iter()
                .filter_map(|((start, end), ty)| ty.map(|ty| HoverInfo { start, end, ty })),
        );
    }
}

fn without_module_prefix(name: &str) -> &str {
    if let Some((id, spelling)) = name
        .strip_prefix("#m")
        .and_then(|name| name.split_once('.'))
        && !id.is_empty()
        && id.bytes().all(|byte| byte.is_ascii_digit())
    {
        spelling.strip_prefix("#packed.").unwrap_or(spelling)
    } else {
        name
    }
}

fn source_type_name(ty: &Type) -> String {
    match ty {
        Type::Cell(scalar) => scalar.to_string(),
        Type::CellArray(..) => {
            let mut dimensions = Vec::new();
            let mut element = ty;
            while let Type::CellArray(inner, length) = element {
                dimensions.push(*length);
                element = inner;
            }
            let mut name = source_type_name(element);
            for length in dimensions {
                match length {
                    Some(length) => write!(name, "[{length}]").expect("writing to a String"),
                    None => name.push_str("[]"),
                }
            }
            name
        }
        Type::CellRecord { name, .. } if name.starts_with("#closure") => "closure".into(),
        Type::CellRecord { name, .. } | Type::CellEnum { name, .. } | Type::CellNominal(name) => {
            nominal_name(name)
        }
        _ => ty.to_string(),
    }
}

fn nominal_name(mut name: &str) -> String {
    // Generic instance names in Checked IR can include cell array element types.
    let mut source = String::new();
    while let Some((before, scalar)) = name.split_once("cell<")
        && let Some((scalar, after)) = scalar.split_once('>')
    {
        source.push_str(before);
        if after.starts_with('[')
            && before.ends_with(['<', ' ', ','])
            && supported_scalar(scalar).is_some()
        {
            source.push_str(scalar);
        } else {
            source.push_str("cell<");
            source.push_str(scalar);
            source.push('>');
        }
        name = after;
    }
    source.push_str(name);
    source
        .split_inclusive(['<', ',', '>'])
        .map(|part| {
            let trimmed = part.trim_start();
            let start = &part[..part.len() - trimmed.len()];
            format!("{start}{}", without_module_prefix(trimmed))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn facts(source: &str) -> (Result<ir::Program, Diagnostic>, Vec<(&str, String)>) {
        let mut hovers = Vec::new();
        let checked = lower_with_hovers(
            vita_parser::parse(source).unwrap(),
            source,
            &mut hovers,
            &mut Vec::new(),
        );
        let facts = hovers
            .into_iter()
            .map(|hover| (&source[hover.start..hover.end], hover.ty))
            .collect();
        (checked, facts)
    }

    #[test]
    fn resolves_bindings_and_uses_in_their_scopes() {
        let (checked, facts) = facts(
            "$n: i64 = 1; ? true { $n = true; print(n); } n += 2; print((n)); \
             $items = [1, 2]; * $item : items { print(item); }",
        );
        checked.unwrap();
        let facts: Vec<_> = facts
            .iter()
            .map(|(name, ty)| (*name, ty.as_str()))
            .collect();
        assert_eq!(
            facts,
            [
                ("n", "i64"),
                ("n", "bool"),
                ("n", "bool"),
                ("n", "i64"),
                ("n", "i64"),
                ("items", "i32[2]"),
                ("item", "i32"),
                ("items", "i32[2]"),
                ("item", "i32"),
            ]
        );
    }

    #[test]
    fn keeps_resolved_types_before_a_semantic_error() {
        let (checked, facts) = facts("$number = 5; print(number); print(unknown);");
        assert!(checked.is_err());
        assert_eq!(
            facts,
            [
                ("number", String::from("i32")),
                ("number", String::from("i32"))
            ]
        );
    }

    #[test]
    fn omits_conflicting_specializations_and_keeps_agreeing_facts() {
        let (checked, facts) =
            facts("fn echo(n) { $ok = true; print(ok); n } print(echo(3)); print(echo(false));");
        checked.unwrap();
        assert_eq!(
            facts,
            [("ok", String::from("bool")), ("ok", String::from("bool"))]
        );
    }

    #[test]
    fn displays_generic_array_arguments_and_pattern_bindings() {
        let (checked, facts) = facts(
            "enum Case<T> { Selected(T), Empty }
             $selected: Case<i32[2]> = Case::Selected([1, 2]);
             selected => { Case::Selected(items) => print(items[0]), Case::Empty => print(0) };",
        );
        checked.unwrap();
        let facts: Vec<_> = facts
            .iter()
            .map(|(name, ty)| (*name, ty.as_str()))
            .collect();
        assert_eq!(
            facts,
            [
                ("selected", "Case<i32[2]>"),
                ("selected", "Case<i32[2]>"),
                ("items", "i32[2]"),
                ("items", "i32[2]"),
            ]
        );
    }

    #[test]
    fn displays_rectangular_array_dimensions_in_source_order() {
        let (checked, facts) =
            facts("$grid = [[1, 2, 3], [4, 5, 6]]; $row = grid[1]; print(row[2]);");
        checked.unwrap();
        let facts: Vec<_> = facts
            .iter()
            .map(|(name, ty)| (*name, ty.as_str()))
            .collect();
        assert_eq!(
            facts,
            [
                ("grid", "i32[2][3]"),
                ("row", "i32[3]"),
                ("grid", "i32[2][3]"),
                ("row", "i32[3]"),
            ]
        );
    }

    #[test]
    fn resolves_lambda_parameters_and_captured_names() {
        let (checked, facts) = facts("$step = 2; $advance = |n: i32| n + step; print(advance(5));");
        checked.unwrap();
        let facts: Vec<_> = facts
            .iter()
            .map(|(name, ty)| (*name, ty.as_str()))
            .collect();
        assert_eq!(
            facts,
            [
                ("step", "i32"),
                ("advance", "closure"),
                ("n", "i32"),
                ("n", "i32"),
                ("step", "i32"),
                ("advance", "closure"),
            ]
        );
    }
}
