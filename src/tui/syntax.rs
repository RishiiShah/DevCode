//! One parser per code block, shared bundled grammars and themes.
use super::theme;
use ratatui::{
    style::{Color, Style},
    text::Span,
};
use std::sync::LazyLock;
use syntect::{easy::HighlightLines, highlighting::ThemeSet, parsing::SyntaxSet};

static SYNTAXES: LazyLock<SyntaxSet> = LazyLock::new(SyntaxSet::load_defaults_nonewlines);
static THEMES: LazyLock<ThemeSet> = LazyLock::new(ThemeSet::load_defaults);

#[derive(Default)]
pub(super) struct Syntax(Option<HighlightLines<'static>>);

impl Syntax {
    pub fn new(token: &str) -> Self {
        Self((|| {
            let syntax = SYNTAXES.find_syntax_by_token(token.split_whitespace().next()?)?;
            let theme_name = if theme::is_light() {
                "InspiredGitHub"
            } else {
                "base16-ocean.dark"
            };
            let syntax_theme = THEMES
                .themes
                .get(theme_name)
                .or_else(|| THEMES.themes.get("base16-ocean.dark"))?;
            Some(HighlightLines::new(syntax, syntax_theme))
        })())
    }

    pub fn line(&mut self, text: &str, base: Style) -> Vec<Span<'static>> {
        // Bound regex work for generated/minified source.
        if text.len() > 4096 {
            self.0 = None;
        } else if let Some(parts) = self
            .0
            .as_mut()
            .and_then(|h| h.highlight_line(text, &SYNTAXES).ok())
        {
            return parts
                .into_iter()
                .map(|(style, token)| {
                    let c = style.foreground;
                    Span::styled(
                        token.to_owned(),
                        base.fg(theme::adaptive_rgb(
                            c.r,
                            c.g,
                            c.b,
                            base.fg.unwrap_or(Color::Reset),
                        )),
                    )
                })
                .collect();
        }
        vec![Span::styled(text.to_owned(), base)]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn oversized_line_disables_stale_parser_state_for_rest_of_block() {
        let base = Style::new().fg(Color::Cyan);
        let mut syntax = Syntax::new("rust");
        let oversized = format!("/*{}", "x".repeat(4095));
        assert_eq!(oversized.len(), 4097);
        assert_eq!(syntax.line(&oversized, base).len(), 1);
        assert_eq!(
            syntax.line("fn main() {}", base),
            vec![Span::styled("fn main() {}", base)]
        );
    }

    #[test]
    fn light_theme_uses_light_syntect_palette() {
        let dark = theme::with_theme("dark", || {
            Syntax::new("rust").line("fn main() {}", Style::new())
        });
        let light = theme::with_theme("light", || {
            Syntax::new("rust").line("fn main() {}", Style::new())
        });
        assert_ne!(dark, light);
        // Light theme syntax colors should remain dark enough to read on light code_surface.
        let keyword = light.iter().find(|s| s.content == "fn").unwrap();
        let Some(Color::Rgb(r, g, b)) = keyword.style.fg else {
            panic!("expected rgb foreground for light syntax token");
        };
        assert!((u16::from(r) + u16::from(g) + u16::from(b)) / 3 < 180);
    }
}
