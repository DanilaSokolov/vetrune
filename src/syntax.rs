//! Small, dependency-free syntax detection and highlighting for the editor.
//!
//! This intentionally is not a parser.  It is a conservative lexer that keeps
//! the original UTF-8 text intact and produces an `egui::LayoutJob`.  That is
//! a useful trade-off for an editor: incomplete source (which is normal while
//! typing) remains renderable, while the common comments, literals, keywords,
//! types, numbers, properties, and markup are easy to distinguish.

use std::{
    hash::{Hash, Hasher},
    path::Path,
    sync::Arc,
};

use eframe::egui::{
    Color32, FontId, Ui,
    text::{Galley, LayoutJob, TextFormat, TextWrapping},
};

/// Names exposed by the editor's language selector.
pub const LANGUAGES: &[&str] = &[
    "Plain Text",
    "Rust",
    "C",
    "C++",
    "C#",
    "Java",
    "Kotlin",
    "Go",
    "Python",
    "JavaScript",
    "TypeScript",
    "Shell",
    "Ruby",
    "PHP",
    "Perl",
    "Lua",
    "Swift",
    "Dart",
    "JSON",
    "TOML",
    "YAML",
    "SQL",
    "HTML",
    "CSS",
    "Markdown",
    "XML",
    "INI",
    "Makefile",
    "Dockerfile",
    "R",
    "GraphQL",
    "Diff",
];

const MAX_HIGHLIGHT_BYTES: usize = 512 * 1024;

/// Detect a language from the shebang, file name, and extension.
///
/// A shebang wins over a misleading extension, then well-known file names,
/// then the final extension.  Unknown or non-UTF-8 paths safely fall back to
/// the localized `Plain Text` key.
pub fn detect(path: Option<&Path>, text: &str) -> &'static str {
    if let Some(language) = shebang_language(text) {
        return language;
    }

    let Some(path) = path else {
        return "Plain Text";
    };
    let file_name = path
        .file_name()
        .and_then(|name| name.to_str())
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();

    let by_name = match file_name.as_str() {
        "dockerfile" | "containerfile" => Some("Dockerfile"),
        name if name.starts_with("dockerfile.") => Some("Dockerfile"),
        "pkgbuild" => Some("Shell"),
        "makefile" | "gnumakefile" => Some("Makefile"),
        "cargo.toml" | "pyproject.toml" | "config.toml" => Some("TOML"),
        "gemfile" | "rakefile" => Some("Ruby"),
        ".bashrc" | ".bash_profile" | ".zshrc" | ".zprofile" | ".profile" => Some("Shell"),
        "docker-compose.yml" | "docker-compose.yaml" => Some("YAML"),
        "package.json" | "tsconfig.json" | "composer.json" => Some("JSON"),
        _ => None,
    };
    if let Some(language) = by_name {
        return language;
    }

    let extension = path
        .extension()
        .and_then(|extension| extension.to_str())
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();
    match extension.as_str() {
        "rs" => "Rust",
        "c" | "h" => "C",
        "cc" | "cp" | "cpp" | "cxx" | "hh" | "hpp" | "hxx" | "ipp" => "C++",
        "cs" => "C#",
        "java" => "Java",
        "kt" | "kts" => "Kotlin",
        "go" => "Go",
        "py" | "pyw" => "Python",
        "js" | "jsx" | "mjs" | "cjs" => "JavaScript",
        "ts" | "tsx" | "mts" | "cts" => "TypeScript",
        "sh" | "bash" | "zsh" | "fish" | "ksh" | "command" => "Shell",
        "rb" | "rake" | "gemspec" => "Ruby",
        "php" | "phtml" => "PHP",
        "pl" | "pm" | "pod" => "Perl",
        "lua" => "Lua",
        "swift" => "Swift",
        "dart" => "Dart",
        "json" | "jsonc" | "geojson" => "JSON",
        "toml" => "TOML",
        "yaml" | "yml" => "YAML",
        "sql" | "psql" => "SQL",
        "html" | "htm" | "xhtml" => "HTML",
        "css" | "scss" | "sass" | "less" => "CSS",
        "md" | "markdown" | "mdown" | "mkdn" => "Markdown",
        "xml" | "xsd" | "xsl" | "xslt" | "svg" => "XML",
        "ini" | "cfg" | "conf" | "desktop" => "INI",
        "mk" | "mak" => "Makefile",
        "r" => "R",
        "graphql" | "gql" => "GraphQL",
        "diff" | "patch" => "Diff",
        _ => "Plain Text",
    }
}

/// Build a non-wrapping, light-theme galley for `text`.
///
/// The last result is retained in egui's temporary data for this editor UI.
/// The cache is deliberately one entry per UI, so an editor with a changing
/// buffer does not accumulate one galley per keystroke.  Very large buffers
/// skip lexical highlighting (and the extra cache allocation) but remain fully
/// visible as plain text.
pub fn layout(ui: &Ui, text: &str, language: &str, font: FontId) -> Arc<Galley> {
    let canonical = canonical_language(language);
    let cache_id = ui.id().with("vetrune-syntax-layout");
    if text.len() > MAX_HIGHLIGHT_BYTES {
        // Large documents bypass highlighting. Don't hash the entire buffer
        // for a cache lookup that cannot hit, or pin a previous document.
        ui.data_mut(|data| data.remove::<LayoutCache>(cache_id));
        return ui.fonts(|fonts| fonts.layout_job(plain_job(text, font)));
    }
    let cache_key = cache_key(text, canonical, &font, ui.ctx().pixels_per_point());
    if let Some(entry) = ui.data(|data| data.get_temp::<LayoutCache>(cache_id))
        && entry.key == cache_key
    {
        return entry.galley;
    }

    let job = highlighted_job(text, canonical, font);
    let galley = ui.fonts(|fonts| fonts.layout_job(job));
    ui.data_mut(|data| {
        data.insert_temp(
            cache_id,
            LayoutCache {
                key: cache_key,
                galley: galley.clone(),
            },
        );
    });
    galley
}

#[derive(Clone)]
struct LayoutCache {
    key: u64,
    galley: Arc<Galley>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum TokenKind {
    Plain,
    Comment,
    Keyword,
    Type,
    String,
    Number,
    Constant,
    Function,
    Property,
    Decorator,
    Heading,
}

#[derive(Clone, Copy)]
struct Span {
    start: usize,
    end: usize,
    kind: TokenKind,
}

fn cache_key(text: &str, language: &str, font: &FontId, pixels_per_point: f32) -> u64 {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    text.hash(&mut hasher);
    language.hash(&mut hasher);
    font.hash(&mut hasher);
    pixels_per_point.to_bits().hash(&mut hasher);
    hasher.finish()
}

fn canonical_language(language: &str) -> &'static str {
    let normalized = language.trim();
    if normalized.eq_ignore_ascii_case("text")
        || normalized.eq_ignore_ascii_case("plaintext")
        || normalized.eq_ignore_ascii_case("plain text")
    {
        return "Plain Text";
    }
    if normalized.eq_ignore_ascii_case("js") {
        return "JavaScript";
    }
    if normalized.eq_ignore_ascii_case("ts") {
        return "TypeScript";
    }
    if normalized.eq_ignore_ascii_case("sh")
        || normalized.eq_ignore_ascii_case("bash")
        || normalized.eq_ignore_ascii_case("shell")
    {
        return "Shell";
    }
    LANGUAGES
        .iter()
        .copied()
        .find(|candidate| candidate.eq_ignore_ascii_case(normalized))
        .unwrap_or("Plain Text")
}

fn shebang_language(text: &str) -> Option<&'static str> {
    let line = text.lines().next()?.trim_start_matches('\u{feff}');
    let shebang = line.strip_prefix("#!")?;
    let mut words = shebang.split_whitespace();
    let mut interpreter = words.next()?.rsplit('/').next()?;
    if interpreter == "env" {
        interpreter = words
            .filter(|word| !word.starts_with('-') && !word.contains('='))
            .next()?;
    }
    let interpreter = interpreter.to_ascii_lowercase();
    let interpreter = interpreter.strip_suffix("3").unwrap_or(&interpreter);
    match interpreter {
        "python" => Some("Python"),
        "node" | "nodejs" | "deno" | "bun" => Some("JavaScript"),
        "ts-node" | "tsx" => Some("TypeScript"),
        "sh" | "bash" | "dash" | "zsh" | "fish" | "ksh" => Some("Shell"),
        "ruby" => Some("Ruby"),
        "perl" => Some("Perl"),
        "php" => Some("PHP"),
        "lua" => Some("Lua"),
        "rscript" => Some("R"),
        _ => None,
    }
}

fn plain_job(text: &str, font: FontId) -> LayoutJob {
    let mut job = LayoutJob::single_section(text.to_owned(), format(font, TokenKind::Plain));
    job.wrap = TextWrapping::no_max_width();
    job
}

fn highlighted_job(text: &str, language: &str, font: FontId) -> LayoutJob {
    if language == "Plain Text" || text.is_empty() {
        return plain_job(text, font);
    }

    let spans = highlight_spans(text, language);
    let mut job = LayoutJob::default();
    job.wrap = TextWrapping::no_max_width();
    job.break_on_newline = true;
    for span in spans {
        job.append(
            &text[span.start..span.end],
            0.0,
            format(font.clone(), span.kind),
        );
    }
    job
}

fn format(font: FontId, kind: TokenKind) -> TextFormat {
    let comment = kind == TokenKind::Comment;
    TextFormat {
        font_id: font,
        color: token_color(kind),
        italics: comment,
        ..Default::default()
    }
}

fn token_color(kind: TokenKind) -> Color32 {
    match kind {
        TokenKind::Plain => Color32::from_rgb(37, 41, 46),
        TokenKind::Comment => Color32::from_rgb(112, 119, 128),
        TokenKind::Keyword => Color32::from_rgb(126, 48, 142),
        TokenKind::Type => Color32::from_rgb(0, 101, 112),
        TokenKind::String => Color32::from_rgb(19, 118, 61),
        TokenKind::Number => Color32::from_rgb(166, 84, 0),
        TokenKind::Constant => Color32::from_rgb(177, 55, 62),
        TokenKind::Function => Color32::from_rgb(9, 91, 153),
        TokenKind::Property => Color32::from_rgb(82, 73, 151),
        TokenKind::Decorator => Color32::from_rgb(143, 76, 13),
        TokenKind::Heading => Color32::from_rgb(108, 46, 148),
    }
}

fn highlight_spans(text: &str, language: &str) -> Vec<Span> {
    let bytes = text.as_bytes();
    let mut spans = Vec::with_capacity((text.len() / 10).min(16_384));
    let mut i = 0;

    while i < bytes.len() {
        if is_markup(language) && text[i..].starts_with("<!--") {
            let end = text[i + 4..]
                .find("-->")
                .map_or(bytes.len(), |offset| i + 4 + offset + 3);
            push_span(&mut spans, i, end, TokenKind::Comment);
            i = end;
            continue;
        }

        if is_markup(language)
            && bytes[i] == b'<'
            && bytes
                .get(i + 1)
                .is_some_and(|b| b.is_ascii_alphabetic() || matches!(b, b'/' | b'!' | b'?'))
            && let Some(end) = markup_tag_end(text, i)
        {
            highlight_markup_tag(text, i, end, &mut spans);
            i = end;
            continue;
        }

        if language == "Diff"
            && (i == 0 || bytes[i - 1] == b'\n')
            && matches!(bytes[i], b'+' | b'-' | b'@')
        {
            let end = text[i..].find('\n').map_or(bytes.len(), |n| n + i);
            let kind = match bytes[i] {
                b'+' => TokenKind::String,
                b'-' => TokenKind::Constant,
                _ => TokenKind::Heading,
            };
            push_span(&mut spans, i, end, kind);
            i = end;
            continue;
        }
        if is_markdown(language) && (i == 0 || bytes[i - 1] == b'\n') && bytes[i] == b'#' {
            let end = text[i..]
                .find('\n')
                .map_or(bytes.len(), |offset| i + offset);
            push_span(&mut spans, i, end, TokenKind::Heading);
            i = end;
            continue;
        }

        if let Some(end) = block_comment_end(text, i, language) {
            push_span(&mut spans, i, end, TokenKind::Comment);
            i = end;
            continue;
        }
        if let Some(end) = line_comment_end(text, i, language) {
            push_span(&mut spans, i, end, TokenKind::Comment);
            i = end;
            continue;
        }

        if let Some(end) = raw_string_end(text, i, language) {
            push_span(&mut spans, i, end, TokenKind::String);
            i = end;
            continue;
        }
        if language == "Rust"
            && bytes[i] == 39
            && let Some(end) = identifier_end(bytes, i + 1)
            && bytes.get(end) != Some(&39)
        {
            push_span(&mut spans, i, end, TokenKind::Decorator);
            i = end;
            continue;
        }
        if let Some(end) = quoted_string_end(text, i, language) {
            push_span(&mut spans, i, end, TokenKind::String);
            i = end;
            continue;
        }

        if (language == "Shell" || language == "Python")
            && bytes[i] == b'$'
            && let Some(end) = variable_end(bytes, i)
        {
            push_span(&mut spans, i, end, TokenKind::Decorator);
            i = end;
            continue;
        }
        if bytes[i] == b'@'
            && let Some(end) = identifier_end(bytes, i + 1)
        {
            push_span(&mut spans, i, end, TokenKind::Decorator);
            i = end;
            continue;
        }
        if language == "Rust" && bytes[i] == b'#' && bytes.get(i + 1) == Some(&b'[') {
            let end = text[i..]
                .find(']')
                .map_or(bytes.len(), |offset| i + offset + 1);
            push_span(&mut spans, i, end, TokenKind::Decorator);
            i = end;
            continue;
        }

        if let Some(end) = number_end(bytes, i) {
            push_span(&mut spans, i, end, TokenKind::Number);
            i = end;
            continue;
        }

        if let Some(end) = identifier_end(bytes, i) {
            let word = &text[i..end];
            let next = skip_ascii_space(bytes, end);
            let kind = classify_identifier(language, word, bytes.get(next).copied());
            push_span(&mut spans, i, end, kind);
            i = end;
            continue;
        }

        let end = next_char_end(text, i);
        push_span(&mut spans, i, end, TokenKind::Plain);
        i = end;
    }

    spans
}

fn push_span(spans: &mut Vec<Span>, start: usize, end: usize, kind: TokenKind) {
    if start >= end {
        return;
    }
    if let Some(previous) = spans.last_mut()
        && previous.end == start
        && previous.kind == kind
    {
        previous.end = end;
    } else {
        spans.push(Span { start, end, kind });
    }
}

fn is_markup(language: &str) -> bool {
    matches!(language, "HTML" | "XML")
}

fn is_markdown(language: &str) -> bool {
    language == "Markdown"
}

fn line_comment_end(text: &str, start: usize, language: &str) -> Option<usize> {
    let bytes = text.as_bytes();
    let delimiter_len = if bytes.get(start..start + 2) == Some(b"//")
        && matches!(
            language,
            "Rust"
                | "C"
                | "C++"
                | "C#"
                | "Java"
                | "Kotlin"
                | "Go"
                | "JavaScript"
                | "TypeScript"
                | "Swift"
                | "Dart"
                | "PHP"
        ) {
        Some(2)
    } else if bytes.get(start..start + 2) == Some(b"--") && matches!(language, "SQL" | "Lua") {
        Some(2)
    } else if bytes.get(start) == Some(&b'#')
        && matches!(
            language,
            "Python"
                | "Ruby"
                | "Shell"
                | "Perl"
                | "R"
                | "TOML"
                | "YAML"
                | "Dockerfile"
                | "Makefile"
                | "INI"
        )
    {
        Some(1)
    } else {
        None
    }?;
    let end = text[start + delimiter_len..]
        .find('\n')
        .map_or(text.len(), |offset| start + delimiter_len + offset);
    Some(end)
}

fn block_comment_end(text: &str, start: usize, language: &str) -> Option<usize> {
    let bytes = text.as_bytes();
    let (opening_len, closing) = if bytes.get(start..start + 2) == Some(b"/*")
        && !matches!(
            language,
            "Plain Text" | "Markdown" | "YAML" | "TOML" | "INI"
        ) {
        (2, "*/")
    } else if bytes.get(start..start + 4) == Some(b"--[[") && language == "Lua" {
        (4, "]]")
    } else {
        return None;
    };
    let end = text[start + opening_len..]
        .find(closing)
        .map_or(text.len(), |offset| {
            start + opening_len + offset + closing.len()
        });
    Some(end)
}

fn raw_string_end(text: &str, start: usize, language: &str) -> Option<usize> {
    if language != "Rust" || text.as_bytes().get(start) != Some(&b'r') {
        return None;
    }
    let bytes = text.as_bytes();
    let mut cursor = start + 1;
    while bytes.get(cursor) == Some(&b'#') {
        cursor += 1;
    }
    if bytes.get(cursor) != Some(&b'"') {
        return None;
    }
    let hashes = cursor - start - 1;
    let closing = format!("\"{}", "#".repeat(hashes));
    let body_start = cursor + 1;
    Some(
        text[body_start..]
            .find(&closing)
            .map_or(text.len(), |offset| body_start + offset + closing.len()),
    )
}

fn quoted_string_end(text: &str, start: usize, language: &str) -> Option<usize> {
    let quote = *text.as_bytes().get(start)?;
    if !matches!(quote, b'\'' | b'"' | b'`') {
        return None;
    }
    if language == "Markdown" && quote != b'`' {
        return None;
    }
    if language == "Python"
        && (text[start..].starts_with("\"\"\"") || text[start..].starts_with("'''"))
    {
        let delimiter = &text[start..start + 3];
        return Some(
            text[start + 3..]
                .find(delimiter)
                .map_or(text.len(), |offset| start + 3 + offset + 3),
        );
    }

    let bytes = text.as_bytes();
    let mut cursor = start + 1;
    while cursor < bytes.len() {
        match bytes[cursor] {
            value if value == quote => return Some(cursor + 1),
            b'\\' => {
                cursor += 1;
                if cursor < bytes.len() {
                    cursor = next_char_end(text, cursor);
                }
            }
            _ => cursor = next_char_end(text, cursor),
        }
    }
    Some(bytes.len())
}

fn markup_tag_end(text: &str, start: usize) -> Option<usize> {
    let bytes = text.as_bytes();
    if bytes.get(start) != Some(&b'<') {
        return None;
    }
    let mut cursor = start + 1;
    let mut quote = None;
    while cursor < bytes.len() {
        let byte = bytes[cursor];
        if let Some(expected) = quote {
            if byte == expected {
                quote = None;
            } else if byte == b'\\' {
                cursor = next_char_end(text, cursor + 1);
                continue;
            }
        } else if matches!(byte, b'\'' | b'"') {
            quote = Some(byte);
        } else if byte == b'>' {
            return Some(cursor + 1);
        }
        cursor = next_char_end(text, cursor);
    }
    None
}

fn highlight_markup_tag(text: &str, start: usize, end: usize, spans: &mut Vec<Span>) {
    let bytes = text.as_bytes();
    let mut cursor = start;
    let mut first_name = true;
    while cursor < end {
        if matches!(bytes[cursor], b'\'' | b'"') {
            let quote_end = quoted_string_end(text, cursor, "HTML")
                .unwrap_or(end)
                .min(end);
            push_span(spans, cursor, quote_end, TokenKind::String);
            cursor = quote_end;
        } else if is_ascii_identifier_start(bytes[cursor]) || bytes[cursor] == b':' {
            let token_start = cursor;
            cursor += 1;
            while cursor < end
                && (is_ascii_identifier_continue(bytes[cursor]) || bytes[cursor] == b'-')
            {
                cursor += 1;
            }
            push_span(
                spans,
                token_start,
                cursor,
                if first_name {
                    TokenKind::Type
                } else {
                    TokenKind::Property
                },
            );
            first_name = false;
        } else {
            let next = next_char_end(text, cursor).min(end);
            push_span(spans, cursor, next, TokenKind::Plain);
            cursor = next;
        }
    }
}

fn classify_identifier(language: &str, word: &str, next: Option<u8>) -> TokenKind {
    if is_constant(word) {
        return TokenKind::Constant;
    }
    if is_keyword(language, word) {
        return TokenKind::Keyword;
    }
    if is_type(word) {
        return TokenKind::Type;
    }
    if next == Some(b'(') {
        return TokenKind::Function;
    }
    if next == Some(b':')
        && matches!(
            language,
            "JSON" | "TOML" | "YAML" | "CSS" | "GraphQL" | "INI"
        )
    {
        return TokenKind::Property;
    }
    TokenKind::Plain
}

fn is_keyword(language: &str, word: &str) -> bool {
    let keywords = match language {
        "Rust" => {
            "as async await break const continue crate dyn else enum extern fn for if impl in let loop match mod move mut pub ref return self static struct super trait type unsafe use where while macro try"
        }
        "C" | "C++" | "C#" | "Java" | "Kotlin" | "Swift" | "Dart" => {
            "abstract as assert base break case catch class const continue default delegate do else enum extends extern finally fixed for foreach fun get goto if implements import in interface internal is let lock namespace new null operator out override package params private protected public readonly ref return sealed set sizeof static struct super switch this throw throws try typeof using var virtual void volatile while"
        }
        "Go" => {
            "break default func interface select case defer go map struct chan else goto package switch const fallthrough if range type continue for import return var"
        }
        "Python" => {
            "and as assert async await break case class continue def del elif else except finally for from global if import in is lambda match nonlocal not or pass raise return try while with yield"
        }
        "JavaScript" | "TypeScript" => {
            "as async await break case catch class const continue debugger default delete do else export extends finally for from function get if implements import in instanceof interface let namespace new of package private protected public return set static super switch this throw try typeof var void while with yield declare abstract readonly keyof infer satisfies type enum"
        }
        "Shell" => {
            "if then else elif fi for while in do done case esac function select time until coproc return exit export local readonly declare typeset set unset source alias unalias"
        }
        "SQL" => {
            "select from where and or not null insert into update delete create alter drop table view index join inner left right full outer on as group by having order asc desc limit offset union all distinct values set begin commit rollback with recursive case when then else end exists like between is primary key foreign references constraint default returning"
        }
        "GraphQL" => {
            "schema scalar type interface union enum input directive extend query mutation subscription fragment on implements repeatable"
        }
        "R" => "if else repeat while function for in next break TRUE FALSE NULL NA NaN Inf",
        "Ruby" => {
            "BEGIN END alias and begin break case class def defined do else elsif end ensure false for if in module next nil not or redo rescue retry return self super then true undef unless until when while yield"
        }
        "PHP" => {
            "and or xor __FILE__ __LINE__ array as break case class const continue declare default die do echo else elseif empty enddeclare endfor endforeach endif endswitch endwhile eval exit extends final finally fn for foreach function global goto if implements include include_once instanceof insteadof interface isset list namespace new print private protected public require require_once return static switch throw trait try unset use var while yield"
        }
        "Perl" => {
            "if elsif else unless while until for foreach continue given when default sub my our local state use package require return last next redo die eval do"
        }
        "Lua" => {
            "and break do else elseif end false for function goto if in local nil not or repeat return then true until while"
        }
        "Dockerfile" => {
            "from run cmd arg label maintainer expose env add copy entrypoint volume user workdir onbuild stopsignal healthcheck shell as"
        }
        "Makefile" => {
            "include export ifeq ifneq ifdef ifndef else endif define endef override private"
        }
        "TOML" | "YAML" | "JSON" | "INI" | "Markdown" => "",
        _ => "",
    };
    keywords.split_ascii_whitespace().any(|keyword| {
        if matches!(language, "SQL" | "Dockerfile") {
            keyword.eq_ignore_ascii_case(word)
        } else {
            keyword == word
        }
    })
}

fn is_constant(word: &str) -> bool {
    matches!(
        word,
        "true"
            | "false"
            | "null"
            | "None"
            | "True"
            | "False"
            | "NULL"
            | "nil"
            | "Nil"
            | "undefined"
            | "NaN"
            | "Infinity"
            | "TRUE"
            | "FALSE"
            | "NA"
            | "Inf"
    )
}

fn is_type(word: &str) -> bool {
    matches!(
        word,
        "bool"
            | "byte"
            | "char"
            | "double"
            | "float"
            | "int"
            | "long"
            | "short"
            | "signed"
            | "unsigned"
            | "void"
            | "usize"
            | "isize"
            | "u8"
            | "u16"
            | "u32"
            | "u64"
            | "u128"
            | "i8"
            | "i16"
            | "i32"
            | "i64"
            | "i128"
            | "f32"
            | "f64"
            | "String"
            | "str"
            | "Vec"
            | "Option"
            | "Result"
            | "Object"
            | "Array"
            | "Promise"
    ) || word.chars().next().is_some_and(char::is_uppercase)
}

fn variable_end(bytes: &[u8], start: usize) -> Option<usize> {
    if bytes.get(start) != Some(&b'$') {
        return None;
    }
    if bytes.get(start + 1) == Some(&b'{') {
        let mut cursor = start + 2;
        while cursor < bytes.len() && bytes[cursor] != b'}' {
            cursor += 1;
        }
        return Some((cursor + 1).min(bytes.len()));
    }
    let end = identifier_end(bytes, start + 1)?;
    (end > start + 1).then_some(end)
}

fn number_end(bytes: &[u8], start: usize) -> Option<usize> {
    let first = *bytes.get(start)?;
    if !first.is_ascii_digit() && !(first == b'.' && bytes.get(start + 1)?.is_ascii_digit()) {
        return None;
    }
    let mut end = start + 1;
    while let Some(byte) = bytes.get(end) {
        if byte.is_ascii_alphanumeric() || matches!(*byte, b'_' | b'.' | b'%') {
            end += 1;
        } else {
            break;
        }
    }
    Some(end)
}

fn identifier_end(bytes: &[u8], start: usize) -> Option<usize> {
    if !is_ascii_identifier_start(*bytes.get(start)?) {
        return None;
    }
    let mut end = start + 1;
    while bytes
        .get(end)
        .is_some_and(|byte| is_ascii_identifier_continue(*byte))
    {
        end += 1;
    }
    Some(end)
}

fn is_ascii_identifier_start(byte: u8) -> bool {
    byte.is_ascii_alphabetic() || byte == b'_' || byte == b'$'
}

fn is_ascii_identifier_continue(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'$')
}

fn skip_ascii_space(bytes: &[u8], mut index: usize) -> usize {
    while bytes
        .get(index)
        .is_some_and(|byte| byte.is_ascii_whitespace())
    {
        index += 1;
    }
    index
}

fn next_char_end(text: &str, start: usize) -> usize {
    text[start..]
        .chars()
        .next()
        .map_or(text.len(), |character| start + character.len_utf8())
}
