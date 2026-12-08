//! Offline Pinyin input backed by `kindle-ime`, loading the shared Pinyin
//! dictionary lazily from `/var/local/kindle-shared/pinyin/dictionary.tsv`
//! (without embedding the 1.3 MB TSV inside the application binary).

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

pub use kindle_ime::{Candidate, InputIntent, InputLanguage};

pub fn bundled_dictionary() -> &'static kindle_ime::Dictionary {
    static DICTIONARY: OnceLock<kindle_ime::Dictionary> = OnceLock::new();
    DICTIONARY.get_or_init(|| {
        let mut candidates: Vec<PathBuf> = Vec::with_capacity(4);
        if let Some(override_path) = std::env::var_os("AIDOKU_PINYIN_DICTIONARY") {
            candidates.push(PathBuf::from(override_path));
        }
        candidates.push(PathBuf::from(kindle_ime::DEFAULT_SHARED_DICTIONARY_PATH));
        candidates.push(PathBuf::from("/mnt/us/aidoku/pinyin/dictionary.tsv"));
        // Host/development checkout fallback on disk (not embedded in the ELF binary).
        candidates.push(
            PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("third_party/kindle-dev-kit/assets/pinyin/dictionary.tsv"),
        );
        let refs: Vec<&Path> = candidates.iter().map(PathBuf::as_path).collect();
        kindle_ime::Dictionary::load_shared_or_embedded(&refs, None)
    })
}

/// Thin Aidoku wrapper binding [`kindle_ime::PinyinInput`] to Aidoku's shared
/// Pinyin dictionary with 8-candidate pages.
#[derive(Clone, Debug, Default)]
pub struct PinyinInput {
    inner: kindle_ime::PinyinInput,
}

impl PinyinInput {
    pub fn new(query: impl Into<String>) -> Self {
        Self {
            inner: kindle_ime::PinyinInput::new(query),
        }
    }

    pub fn set_query(&mut self, value: impl Into<String>) {
        self.inner.set_query(value.into());
    }

    pub fn clear(&mut self) {
        self.inner.clear();
    }

    pub fn all_candidates(&self) -> Vec<Candidate> {
        self.inner
            .lookup_candidates(|comp| bundled_dictionary().suggestions(comp))
    }

    pub fn candidates(&self) -> Vec<String> {
        self.inner
            .candidates_with(|comp| bundled_dictionary().suggestions(comp))
    }

    pub fn candidate_page_count(&self) -> usize {
        self.inner
            .candidate_page_count_with(|comp| bundled_dictionary().suggestions(comp))
    }

    pub fn choose(&mut self, text: &str) -> bool {
        self.inner
            .choose_with(text, |comp| bundled_dictionary().suggestions(comp))
    }

    pub fn commit_first(&mut self) {
        let _ = self.inner.commit_first(bundled_dictionary());
    }

    pub fn press(&mut self, key: &str) -> InputIntent {
        self.inner
            .press_with(key, |comp| bundled_dictionary().suggestions(comp))
    }
}

/// Input facade shared by the search, local import, and source configuration forms.
/// The committed text and editable Pinyin composition are deliberately separate.
#[derive(Clone, Debug, Default)]
pub struct KeyboardInput {
    input: PinyinInput,
}

impl KeyboardInput {
    pub fn set_text(&mut self, text: &str) {
        self.input.set_query(text);
    }

    /// Switching layouts commits an unfinished composition without dropping text.
    pub fn set_mode(&mut self, mode: &str) {
        let _ = self.input.inner.set_mode(mode, bundled_dictionary());
    }

    pub fn key(&mut self, key: &str) -> InputIntent {
        self.input.press(key)
    }

    pub fn backspace(&mut self) {
        self.input.press("backspace");
    }

    pub fn choose(&mut self, candidate: &str) -> bool {
        self.input.choose(candidate)
    }

    pub fn text(&self) -> &str {
        &self.input.inner.query
    }

    pub fn composition(&self) -> &str {
        &self.input.inner.composition
    }

    pub fn candidates(&self) -> Vec<String> {
        self.input.candidates()
    }

    /// Returns a one-based page and total count; an empty composition uses (1, 1).
    pub fn candidate_pagination(&self) -> (usize, usize) {
        let count = self.input.candidate_page_count();
        (self.input.inner.candidate_page.min(count - 1) + 1, count)
    }

    /// Candidate pages are clamped at both ends; a signed delta never wraps.
    pub fn candidate_page(&mut self, delta: i32) {
        let last = self.input.candidate_page_count().saturating_sub(1);
        self.input.inner.candidate_page = self
            .input
            .inner
            .candidate_page
            .saturating_add_signed(delta as isize)
            .min(last);
    }

    pub fn commit(&mut self) -> String {
        self.input.commit_first();
        self.input.inner.query.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn type_pinyin(value: &str) -> PinyinInput {
        let mut input = PinyinInput::default();
        for character in value.chars() {
            input.press(&character.to_string());
        }
        input
    }

    #[test]
    fn compositions_without_letters_do_not_access_the_dictionary() {
        for composition in [
            "",
            "'",
            "123",
            " -\t",
            "\u{4e2d}\u{6587}",
            "\u{ff4e}\u{ff49}",
        ] {
            let mut input = kindle_ime::PinyinInput::default();
            input.composition = composition.into();
            assert!(
                input
                    .lookup_candidates(|_| panic!("dictionary was accessed"))
                    .is_empty()
            );
            assert_eq!(input.candidate_page_count_with(|_| panic!("accessed")), 1);
        }
    }

    #[test]
    fn bundled_dictionary_is_substantive_and_candidates_are_not_a_mock_table() {
        assert!(bundled_dictionary().key_count() > 10_000);
        for pinyin in ["zhongguo", "dushu", "tushuguan", "weixin", "shijie"] {
            let input = type_pinyin(pinyin);
            assert!(
                input.candidates().iter().any(|text| !text.is_ascii()),
                "{pinyin}"
            );
        }
    }

    #[test]
    fn choosing_a_candidate_preserves_a_continuous_unconverted_suffix() {
        let mut input = type_pinyin("zhongguoxyz");
        let candidate = input
            .all_candidates()
            .into_iter()
            .find(|candidate| candidate.consumed == 8 && !candidate.text.is_ascii())
            .expect("Leading dictionary phrase");
        assert!(input.choose(&candidate.text));
        assert_eq!(input.inner.composition, "xyz");
        assert!(!input.inner.query.is_empty());
    }

    #[test]
    fn backspace_removes_composition_before_committed_unicode() {
        let mut input = PinyinInput::new("\u{4e66}");
        input.press("a");
        input.press("backspace");
        assert_eq!(input.inner.query, "\u{4e66}");
        assert!(input.inner.composition.is_empty());
        input.press("backspace");
        assert!(input.inner.query.is_empty());
    }

    #[test]
    fn english_numeric_and_caps_keys_have_real_effects() {
        let mut input = PinyinInput::default();
        input.press("language");
        input.press("shift");
        input.press("a");
        input.press("numeric");
        input.press("1");
        input.press("@");
        input.press("numeric");
        assert_eq!(input.inner.language, InputLanguage::English);
        assert_eq!(input.inner.query, "A1@");
    }

    #[test]
    fn submission_commits_candidates_and_retains_unknown_spelling() {
        let mut input = type_pinyin("zhongguo");
        assert_eq!(input.press("submit"), InputIntent::Submit);
        assert!(input.inner.composition.is_empty());
        assert!(!input.inner.query.is_ascii());
        let mut unknown = type_pinyin("qzxqzx");
        assert_eq!(unknown.press("submit"), InputIntent::Submit);
        assert!(!unknown.inner.query.is_empty());
    }

    #[test]
    fn eight_candidate_pages_preserve_dictionary_order_and_space_commits_ninth() {
        let mut input = type_pinyin("s");
        let expected: Vec<_> = input
            .all_candidates()
            .into_iter()
            .map(|candidate| candidate.text)
            .collect();
        assert!(expected.len() > 16);
        assert_eq!(input.candidate_page_count(), expected.len().div_ceil(8));
        input.press("candidate-next");
        assert_eq!(input.candidates().first(), Some(&expected[8]));
        input.press("space");
        assert_eq!(input.inner.query, expected[8]);
        assert!(input.inner.composition.is_empty());
        assert_eq!(input.inner.candidate_page, 0);
    }

    #[test]
    fn facade_preserves_text_switches_modes_and_pages_safely() {
        let mut input = KeyboardInput::default();
        input.set_text("Manga ");
        for character in "tushuguan".chars() {
            input.key(&character.to_string());
        }
        let candidate = input
            .candidates()
            .into_iter()
            .find(|text| !text.is_ascii())
            .expect("Dictionary phrase");
        assert!(input.choose(&candidate));
        assert_eq!(input.commit(), format!("Manga {candidate}"));

        let mut paging = KeyboardInput::default();
        assert_eq!(paging.candidate_pagination(), (1, 1));
        paging.key("s");
        let page_count = paging.input.all_candidates().len().div_ceil(8);
        assert!(page_count > 2);
        paging.candidate_page(i32::MAX);
        assert_eq!(paging.candidate_pagination(), (page_count, page_count));
        paging.candidate_page(i32::MIN);
        assert_eq!(paging.candidate_pagination(), (1, page_count));
        paging.set_text("\u{4e66}\u{67b6}");
        paging.backspace();
        assert_eq!(paging.text(), "\u{4e66}");
    }
}
