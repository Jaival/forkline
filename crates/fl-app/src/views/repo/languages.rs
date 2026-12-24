//! GitHub's colours of the common languages, from linguist's `languages.yml`
//! (MIT License).

use fl_types::LanguageShare;

/// Percent share per language, largest first. Empty when there are no bytes.
pub(super) fn shares(languages: &[LanguageShare]) -> Vec<(String, f32)> {
    let total: u64 = languages.iter().map(|l| l.bytes).sum();
    if total == 0 {
        return Vec::new();
    }
    let mut shares: Vec<_> =
        languages.iter().map(|l| (l.name.clone(), (l.bytes as f64 / total as f64 * 100.) as f32)).collect();
    shares.sort_by(|a, b| b.1.total_cmp(&a.1));
    shares
}

/// GitHub's colour of a language, if it is one of the common ones.
pub(super) fn color(name: &str) -> Option<u32> {
    COLORS.binary_search_by_key(&name, |(n, _)| n).ok().map(|i| COLORS[i].1)
}

/// Sorted by name.
const COLORS: [(&str, u32); 86] = [
    ("Assembly", 0x6e4c13),
    ("Astro", 0xff5a03),
    ("Batchfile", 0xc1f12e),
    ("C", 0x555555),
    ("C#", 0x7355dd),
    ("C++", 0xf34b7d),
    ("CMake", 0xda3434),
    ("CSS", 0x663399),
    ("Clojure", 0xdb5855),
    ("CoffeeScript", 0x244776),
    ("Crystal", 0x000100),
    ("Cuda", 0x3a4e3a),
    ("D", 0xba595e),
    ("Dart", 0x00b4ab),
    ("Dockerfile", 0x384d54),
    ("Elixir", 0x8847b9),
    ("Elm", 0x60b5cc),
    ("Emacs Lisp", 0xc065db),
    ("Erlang", 0xb83998),
    ("F#", 0xb845fc),
    ("Fortran", 0x4d41b1),
    ("GDScript", 0x355570),
    ("GLSL", 0x5686a5),
    ("Gleam", 0xffaff3),
    ("Go", 0x00add8),
    ("Groovy", 0x4298b8),
    ("HCL", 0x844fba),
    ("HLSL", 0xaace60),
    ("HTML", 0xe34c26),
    ("Handlebars", 0xf7931e),
    ("Haskell", 0x5e5086),
    ("Inno Setup", 0x264b99),
    ("Java", 0xb07219),
    ("JavaScript", 0xf1e05a),
    ("Jinja", 0xa52a22),
    ("Julia", 0xa270ba),
    ("Jupyter Notebook", 0xda5b0b),
    ("Just", 0x384d54),
    ("Kotlin", 0xa97bff),
    ("Less", 0x1d365d),
    ("Lua", 0x000080),
    ("MATLAB", 0xe16737),
    ("MDX", 0xfcb32c),
    ("Makefile", 0x427819),
    ("Mako", 0x7e858d),
    ("Mustache", 0x724b3b),
    ("Nim", 0xffc200),
    ("Nix", 0x7e7eff),
    ("OCaml", 0xef7a08),
    ("Objective-C", 0x438eff),
    ("Objective-C++", 0x6866fb),
    ("Odin", 0x60affe),
    ("PHP", 0x4f5d95),
    ("PLpgSQL", 0x336790),
    ("Pascal", 0xe3f171),
    ("Perl", 0x0298c3),
    ("PowerShell", 0x012456),
    ("Prolog", 0x74283c),
    ("Python", 0x3572a5),
    ("QML", 0x44a51c),
    ("R", 0x198ce7),
    ("Racket", 0x3c5caa),
    ("Roff", 0xecdebe),
    ("Ruby", 0x701516),
    ("Rust", 0xdea584),
    ("SCSS", 0xc6538c),
    ("SQL", 0xe38c00),
    ("Sass", 0xa53b70),
    ("Scala", 0xc22d40),
    ("Scheme", 0x1e4aec),
    ("Shell", 0x89e051),
    ("Solidity", 0xaa6746),
    ("Starlark", 0x76d275),
    ("Svelte", 0xff3e00),
    ("Swift", 0xf05138),
    ("Tcl", 0xe4cc98),
    ("TeX", 0x3d6117),
    ("TypeScript", 0x3178c6),
    ("Typst", 0x239dad),
    ("V", 0x4f87c4),
    ("Vim Script", 0x199f4b),
    ("Visual Basic .NET", 0x945db7),
    ("Vue", 0x41b883),
    ("WGSL", 0x1a5e9a),
    ("WebAssembly", 0x04133b),
    ("Zig", 0xec915c),
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shares_sort_largest_first() {
        let langs = |l: &[(&str, u64)]| l.iter().map(|(n, b)| LanguageShare { name: (*n).into(), bytes: *b }).collect::<Vec<_>>();
        assert_eq!(shares(&langs(&[("Go", 1), ("Rust", 3)])), [("Rust".to_owned(), 75.), ("Go".to_owned(), 25.)]);
        assert!(shares(&langs(&[("Go", 0)])).is_empty());
    }

    #[test]
    fn languages_have_the_colours_of_github() {
        assert!(COLORS.is_sorted_by_key(|(name, _)| *name));
        assert_eq!(color("Rust"), Some(0xdea584));
        assert_eq!(color("Zig"), Some(0xec915c));
        assert_eq!(color("Not a language"), None);
    }
}
