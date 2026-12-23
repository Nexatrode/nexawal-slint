These gettext files bundle the shared GPUI/mobile translations for Slint's
`@tr` calls. Regenerate them after changing UI strings:

```sh
python3 scripts/update-translations.py
```

The generator uses exact catalog keys and a small, explicitly reviewed list of
equivalent labels. It never guesses translations from similar strings. Missing
entries use English source text. `coverage.json` lists every missing key and
every alias used, by language; the number of language choices does not imply
complete translation coverage.

The imported catalog contains machine translation drafts, as documented in
GPUI's translation review notes. Native-speaker review is still required for
security-critical copy. Bundled legal documents and diagnostics may remain in
English. Runtime Rust strings must call `l10n::translate` or `interpolate` to
participate in localization; importing the catalog does not translate literals
automatically.
