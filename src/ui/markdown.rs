//! Semantic Markdown colors shared by Chat and pull request descriptions.
use super::{TextStyle, color};
use crate::theme;
use rune_kit::{
    Markdown, MarkdownStyle,
    syntax::{Syntax, SyntaxTheme},
};

pub(crate) fn document(source: &str) -> Markdown {
    // Rune couples table scrolling and unwrapped code. Keep code within the text column.
    Markdown::new(source).selectable(true).scroll_wide(true).wrap_code(true)
}

pub(crate) fn style(body: TextStyle) -> MarkdownStyle {
    let dark = theme::active().is_dark();
    let added = color(theme::ANSI_BRIGHT_GREEN);
    let removed = color(theme::ERROR_TEXT);
    let syntax = SyntaxTheme::neutral(dark)
        .with(Syntax::Keyword, color(theme::SYNTAX_KEYWORD))
        .with(Syntax::String, color(theme::SYNTAX_STRING))
        .with(Syntax::Regex, color(theme::SYNTAX_STRING))
        .with(Syntax::Number, color(theme::SYNTAX_LITERAL))
        .with(Syntax::Comment, color(theme::MUTED))
        .with(Syntax::Type, color(theme::SYNTAX_NAME))
        .with(Syntax::Function, color(theme::SYNTAX_NAME))
        .with(Syntax::Property, color(theme::SYNTAX_NAME))
        .with(Syntax::Attribute, color(theme::SYNTAX_NAME))
        .with(Syntax::Parameter, color(theme::PROSE))
        .with(Syntax::Variable, color(theme::PROSE))
        .with(Syntax::Punctuation, color(theme::PROSE))
        .with(Syntax::Operator, color(theme::PROSE))
        .with(Syntax::Inserted, added)
        .with(Syntax::Deleted, removed)
        .with(Syntax::Heading, color(theme::ACCENT_TEXT))
        .with(Syntax::Link, color(theme::LINK));
    // Keep even a third-level heading larger than an adjacent bold sentence.
    let heading = |extra: f32| TextStyle {
        size: body.size + extra,
        weight: 650.,
        line_height: body.line_height + extra,
        ..body
    };
    MarkdownStyle::neutral(dark)
        .body_font(body)
        .text(color(theme::PROSE))
        .muted(color(theme::MUTED))
        .strong_weight(650.)
        .strong_color(color(theme::STRONG))
        .emphasis_color(color(theme::IRIS))
        .heading_font(1, heading(6.))
        .heading_font(2, heading(4.))
        .heading_font(3, heading(2.))
        .heading_font(4, heading(1.))
        .heading_color(color(theme::ACCENT_TEXT))
        .link(color(theme::LINK))
        .link_hover(color(theme::INFO))
        .inline_code_bg(color(theme::INLINE_CODE_BG))
        .inline_code_pad(5.)
        .inline_code_text(color(theme::SYNTAX_LITERAL))
        .code_block(color(theme::FIELD), color(theme::BORDER))
        .code_block_padding(16., 14.)
        .code_block_text(color(theme::TEXT))
        .syntax_theme(syntax)
        .diff(added.alpha(0.07), removed.alpha(0.07))
        .diff_text(added, removed)
        .quote(color(theme::BORDER), 2., 10., color(theme::MUTED))
        .table_outline(Some(color(theme::MUTED).alpha(0.50)))
        .table_rules(color(theme::MUTED).alpha(0.68))
        .table_column_rules(Some(color(theme::MUTED).alpha(0.25)))
        .table_header_fill(color(theme::LINK).alpha(0.13))
        .table_header_text(color(theme::TEXT))
        .table_header_rule(color(theme::LINK).alpha(0.75))
        .table_header_weight(650.)
        .table_row_hover(Some(color(theme::LINK).alpha(0.08)))
        .table_cell_padding(9., 7.)
        .table_flush_left(false)
        .table_tabular_figures(true)
        // Give a narrow table's spare width to its columns, so its outline never
        // encloses an empty strip beside the last column.
        .table_full_width(true)
        .rule(color(theme::BORDER))
}
