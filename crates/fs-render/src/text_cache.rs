//! A cache of text widths, keyed by font and text.
//!
//! Measuring goes through the platform's text engine (in `fs-app`), which
//! is far slower than a hash lookup; autofitting a column measures every
//! value in it, often the same strings again.

use std::collections::HashMap;

/// Text widths in points by (font, text). The font is a CSS font shorthand
/// such as `"11pt Calibri"`; its size is part of it.
#[derive(Debug, Default)]
pub struct TextWidthCache {
    widths: HashMap<(String, String), f64>,
    limit: usize,
}

impl TextWidthCache {
    /// Entries kept before the cache starts over, by default.
    pub const DEFAULT_LIMIT: usize = 100_000;

    /// An empty cache holding up to [`Self::DEFAULT_LIMIT`] entries.
    pub fn new() -> Self {
        Self::with_limit(Self::DEFAULT_LIMIT)
    }

    /// An empty cache holding up to `limit` entries; past that it empties
    /// itself (simple, and measuring again is only slow, never wrong).
    pub fn with_limit(limit: usize) -> Self {
        Self {
            widths: HashMap::new(),
            limit: limit.max(1),
        }
    }

    /// The width of `text` in `font`, measured with `measure` the first
    /// time.
    pub fn width(
        &mut self,
        font: &str,
        text: &str,
        measure: impl FnOnce(&str, &str) -> f64,
    ) -> f64 {
        if let Some(&width) = self.widths.get(&(font.to_owned(), text.to_owned())) {
            return width;
        }
        let width = measure(font, text);
        if self.widths.len() >= self.limit {
            self.widths.clear();
        }
        self.widths
            .insert((font.to_owned(), text.to_owned()), width);
        width
    }

    /// How many widths are kept.
    pub fn len(&self) -> usize {
        self.widths.len()
    }

    /// Whether nothing is kept.
    pub fn is_empty(&self) -> bool {
        self.widths.is_empty()
    }

    /// Forgets every width (after a font or scale change).
    pub fn clear(&mut self) {
        self.widths.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn measures_once() {
        let mut cache = TextWidthCache::new();
        let mut calls = 0;
        let mut measure = |cache: &mut TextWidthCache, text: &str| {
            cache.width("11pt Calibri", text, |_, t| {
                calls += 1;
                t.len() as f64 * 7.0
            })
        };
        assert_eq!(measure(&mut cache, "abc"), 21.0);
        assert_eq!(measure(&mut cache, "abc"), 21.0);
        assert_eq!(measure(&mut cache, "abcd"), 28.0);
        assert_eq!(calls, 2);
        assert_eq!(cache.len(), 2);
    }

    #[test]
    fn fonts_are_part_of_the_key() {
        let mut cache = TextWidthCache::new();
        assert_eq!(cache.width("11pt A", "x", |_, _| 5.0), 5.0);
        assert_eq!(cache.width("12pt A", "x", |_, _| 6.0), 6.0);
    }

    #[test]
    fn starts_over_at_the_limit() {
        let mut cache = TextWidthCache::with_limit(2);
        cache.width("f", "a", |_, _| 1.0);
        cache.width("f", "b", |_, _| 1.0);
        cache.width("f", "c", |_, _| 1.0);
        assert_eq!(cache.len(), 1);
        cache.clear();
        assert!(cache.is_empty());
    }
}
