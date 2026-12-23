//! The shared GPUI/mobile catalog with explicit in-app language selection.

use std::{collections::HashMap, sync::OnceLock};

type Catalog = HashMap<String, HashMap<String, String>>;
static CATALOG: OnceLock<Catalog> = OnceLock::new();

fn catalog() -> &'static Catalog {
    CATALOG.get_or_init(|| {
        let raw: Catalog = serde_json::from_str(include_str!("../assets/l10n.json"))
            .expect("the bundled translation catalog must be valid");
        raw.into_iter()
            .map(|(language, strings)| (language.to_lowercase(), strings))
            .collect()
    })
}

pub fn languages() -> Vec<String> {
    // Preserve the catalog's canonical spelling for Slint's gettext selector.
    static LANGUAGES: OnceLock<Vec<String>> = OnceLock::new();
    LANGUAGES
        .get_or_init(|| {
            let raw: Catalog = serde_json::from_str(include_str!("../assets/l10n.json"))
                .expect("the bundled translation catalog must be valid");
            let mut languages: Vec<_> = raw.into_keys().collect();
            languages.sort_by_key(|language| language.to_lowercase());
            languages
        })
        .clone()
}

pub fn canonical_language(language: &str) -> String {
    let languages = languages();
    for candidate in candidates_for(language) {
        if let Some(code) = languages
            .iter()
            .find(|code| code.to_lowercase() == candidate)
        {
            return code.clone();
        }
    }
    "en".into()
}

pub fn translate(language: &str, key: &str) -> String {
    for candidate in candidates_for(language) {
        if let Some(text) = catalog()
            .get(&candidate)
            .and_then(|strings| strings.get(key))
            && !text.trim().is_empty()
        {
            return text.clone();
        }
    }
    key.to_string()
}

/// Replace numbered arguments once, so inserted paths and RPC errors remain literal.
pub fn interpolate(language: &str, key: &str, arguments: &[String]) -> String {
    let template = translate(language, key);
    let mut result = String::new();
    let mut rest = template.as_str();
    while let Some(start) = rest.find('{') {
        result.push_str(&rest[..start]);
        rest = &rest[start..];
        if let Some(end) = rest.find('}')
            && let Ok(index) = rest[1..end].parse::<usize>()
            && let Some(argument) = arguments.get(index)
        {
            result.push_str(argument);
            rest = &rest[end + 1..];
            continue;
        }
        result.push('{');
        rest = &rest[1..];
    }
    result.push_str(rest);
    result
}

fn candidates_for(language: &str) -> Vec<String> {
    let mut values = Vec::new();
    for language in language.split(':') {
        let mut candidate = language
            .split(['.', '@'])
            .next()
            .unwrap_or("")
            .trim()
            .replace('_', "-")
            .to_lowercase();
        if candidate == "zh" || candidate.starts_with("zh-cn") || candidate.starts_with("zh-sg") {
            candidate = "zh-hans".into();
        } else if candidate.starts_with("zh-tw")
            || candidate.starts_with("zh-hk")
            || candidate.starts_with("zh-mo")
        {
            candidate = "zh-hant".into();
        } else {
            for (alias, language) in [("tl", "fil"), ("iw", "he"), ("in", "id"), ("no", "nb")] {
                if candidate == alias || candidate.starts_with(&format!("{alias}-")) {
                    candidate.replace_range(..alias.len(), language);
                    break;
                }
            }
        }
        loop {
            if !candidate.is_empty() && !values.contains(&candidate) {
                values.push(candidate.clone());
            }
            match candidate.rfind('-') {
                Some(position) => candidate.truncate(position),
                None => break,
            }
        }
    }
    if !values.iter().any(|value| value == "en") {
        values.push("en".into());
    }
    values
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catalog_languages_and_aliases_resolve() {
        assert!(languages().contains(&"en".into()));
        assert!(languages().contains(&"zh-Hans".into()));
        assert_eq!(candidates_for("zh_CN.UTF-8")[0], "zh-hans");
        assert_eq!(candidates_for("zh_TW")[0], "zh-hant");
        assert!(candidates_for("tl_PH").contains(&"fil".into()));
        assert_eq!(translate("fr-CA", "Settings"), translate("fr", "Settings"));
        assert_ne!(translate("fr", "Settings"), "Settings");
        assert_eq!(translate("unknown", "A missing key"), "A missing key");
    }

    #[test]
    fn arguments_are_not_recursively_interpreted() {
        assert_eq!(
            interpolate("en", "{1}: {0}", &["{1}".into(), "Error".into()]),
            "Error: {1}"
        );
    }

    #[test]
    fn every_locale_contains_english_keys() {
        for (language, strings) in catalog() {
            for key in catalog()["en"].keys() {
                assert!(
                    strings
                        .get(key)
                        .is_some_and(|value| !value.trim().is_empty()),
                    "missing {language}: {key}"
                );
            }
        }
    }
}
