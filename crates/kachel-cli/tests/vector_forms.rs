//! The vector forms of the standard packages (ADR 0084, #190): every form of `VECTOR_FORMS` is a function of its
//! package whose header takes the vector of its size and no other, and a number form is a function or an intrinsic of
//! its package (the built-in `min` and `max` have none in a package).

use kachel_std::{INTRINSICS, PACKAGES, VECTOR_FORMS};

/// The text of all source files of a standard package.
fn source_of(package: &str) -> String {
    let files = PACKAGES.iter().find(|p| p.path == package).expect("the table names a standard package").files;
    files.iter().map(|(_, text)| *text).collect::<Vec<_>>().join("\n")
}

/// The header line of `fn name(`, if the package declares it.
fn header(source: &str, name: &str) -> Option<String> {
    let start = source.find(&format!("fn {name}("))?;
    let rest = &source[start..];
    Some(rest[..rest.find('\n').unwrap_or(rest.len())].to_string())
}

#[test]
fn every_form_takes_the_vector_of_its_size_and_no_other() {
    for form in VECTOR_FORMS {
        let source = source_of(form.package);
        for (i, name) in form.forms.iter().enumerate() {
            let size = i + 2;
            let line =
                header(&source, name).unwrap_or_else(|| panic!("`{name}` is not a function of `{}`", form.package));
            assert!(line.contains(&format!("Vec{size}")), "`{line}` does not take Vec{size}");
            for other in (2..=4).filter(|n| *n != size) {
                assert!(!line.contains(&format!("Vec{other}")), "`{line}` takes Vec{other} too");
            }
        }
    }
}

#[test]
fn every_number_form_is_a_function_or_an_intrinsic_of_its_package() {
    for form in VECTOR_FORMS.iter().filter(|f| !f.vector_only && f.name != "min" && f.name != "max") {
        let declared = header(&source_of(form.package), form.name).is_some()
            || INTRINSICS.iter().any(|i| i.package == form.package && i.name == form.name);
        assert!(declared, "`{}` has no number form in `{}`", form.name, form.package);
    }
}

#[test]
fn a_vector_only_function_has_its_vec2_form_under_its_own_name() {
    for form in VECTOR_FORMS.iter().filter(|f| f.vector_only) {
        assert_eq!(form.forms[0], form.name, "the public `{}` is its `Vec2` form", form.name);
        let public = format!("pub fn {}(", form.name);
        assert!(source_of(form.package).contains(&public), "`{}` is not a public function", form.name);
    }
}
