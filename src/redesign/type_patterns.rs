use super::*;

/// Built-in type groups classify a statically known source type. No runtime
/// value or tag is needed, and the bound value retains its concrete type.
fn in_group(name: &str, ty: &Type) -> Option<bool> {
    let scalar = match ty {
        Type::Scalar(s) | Type::Cell(s) => Some(*s),
        _ => None,
    };
    Some(match name {
        "Integer" => scalar.is_some_and(Scalar::integer),
        "SignedInteger" => scalar.is_some_and(|s| s.integer() && s.signed()),
        "UnsignedInteger" => scalar.is_some_and(|s| s.integer() && !s.signed()),
        "Float" => scalar.is_some_and(Scalar::floating),
        "Number" => scalar.is_some_and(|s| s.integer() || s.floating()),
        "String" => scalar == Some(Scalar::Str),
        "Character" => scalar == Some(Scalar::Char),
        "Boolean" => scalar == Some(Scalar::Bool),
        "Literal" => scalar.is_some_and(|s| s != Scalar::Octets),
        _ => return None,
    })
}

impl Compiler<'_> {
    fn matches_type_pattern(
        &self,
        pattern: &ast::Type,
        ty: &Type,
        generics: &HashMap<String, Type>,
        span: Span,
    ) -> Result<bool, Diagnostic> {
        if let ast::Type::Named { path, args } = pattern
            && let [name] = path.as_slice()
            && args.is_empty()
        {
            if let Some(matches) = in_group(name, ty) {
                return Ok(matches);
            }
            if self.classes.contains_class(name) {
                return Ok(self.classes.implements(ty, name));
            }
        }
        let expected = self.annotation(pattern, generics, span)?;
        // An array with an unspecified length matches any known extent. Dispatch
        // on a fixed extent needs static evidence; it must not read runtime data.
        Ok(require_type(Some(&expected), &source_type(ty), span).is_ok())
    }
    pub(super) fn select_mapping_arm<'arm>(
        &self,
        arms: &'arm [ast::MappingArm],
        actual: &Type,
        generics: &HashMap<String, Type>,
        span: Span,
    ) -> Result<&'arm ast::MappingArm, Diagnostic> {
        for arm in arms {
            for pattern in &arm.patterns {
                if let Some(pattern) = pattern
                    && !self.matches_type_pattern(pattern, actual, generics, span)?
                {
                    continue;
                }
                return Ok(arm);
            }
        }
        Err(Diagnostic::new(
            span,
            format!("no variadic mapping arm matches {}", source_type(actual)),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn groups_follow_the_source_type_hierarchy() {
        for scalar in [
            I32,
            Scalar::Usize,
            Scalar::Float(128),
            Scalar::Bool,
            Scalar::Str,
            Scalar::Char,
            Scalar::Octets,
        ] {
            let ty = Type::Cell(scalar);
            assert_eq!(in_group("Literal", &ty), Some(scalar != Scalar::Octets));
            assert_eq!(
                in_group("Number", &ty),
                Some(scalar.integer() || scalar.floating())
            );
            assert_eq!(in_group("SignedInteger", &ty), Some(scalar == I32));
            assert_eq!(
                in_group("UnsignedInteger", &ty),
                Some(scalar == Scalar::Usize)
            );
        }
        assert_eq!(in_group("Literal", &Type::Unit), Some(false));
        assert_eq!(in_group("Dog", &Type::Unit), None);
    }
}
