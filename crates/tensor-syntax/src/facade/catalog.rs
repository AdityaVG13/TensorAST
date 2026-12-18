//! The one list of shipped languages. `catalog!(emit)` calls `emit!` with every
//! row; the roster ([`super::roster::SPECS`]), the `Language` constants and the
//! build script's embedded-file table all expand from it, and the build script
//! refuses a language file without a row or a row without a file.
//!
//! Row: `ID "name" "grammar dir" [extensions] [basenames] [#! interpreters]
//! [leading text]`.

macro_rules! catalog {
    ($emit:ident) => {
        $emit! {
            RUST "rust" "rust" ["rs"] [] [] [];
            PYTHON "python" "python" ["py" "pyi"] [] ["python" "python3"] [];
            JAVASCRIPT "javascript" "javascript" ["js" "mjs" "cjs" "jsx"] [] ["node" "bun" "deno"] [];
            TYPESCRIPT "typescript" "typescript" ["ts" "mts" "cts"] [] [] [];
            TSX "tsx" "tsx" ["tsx"] [] [] [];
            GO "go" "go" ["go"] [] [] [];
            JAVA "java" "java" ["java"] [] [] [];
            C "c" "c" ["c" "h"] [] [] [];
            CPP "cpp" "cpp" ["cc" "cpp" "cxx" "hpp" "hh" "hxx" "ipp" "cu" "cuh"] [] [] [];
            CSHARP "csharp" "c_sharp" ["cs"] [] [] [];
            KOTLIN "kotlin" "kotlin" ["kt" "kts"] [] [] [];
            RUBY "ruby" "ruby" ["rb"] ["Gemfile" "Rakefile"] ["ruby"] [];
            PHP "php" "php" ["php"] [] ["php"] [];
            SWIFT "swift" "swift" ["swift"] [] [] [];
            DART "dart" "dart" ["dart"] [] [] [];
            MOONBIT "moonbit" "moonbit" ["mbt" "mbti" "mbtx"] [] [] [];
            LUA "lua" "lua" ["lua"] [] ["lua"] [];
            BASH "bash" "bash" ["sh" "bash" "zsh"] [] ["bash" "sh" "zsh"] [];
            ZIG "zig" "zig" ["zig"] [] [] [];
            SCALA "scala" "scala" ["scala" "sc"] [] [] [];
            HASKELL "haskell" "haskell" ["hs"] [] [] [];
            ELIXIR "elixir" "elixir" ["ex" "exs"] [] ["elixir"] [];
            JULIA "julia" "julia" ["jl"] [] ["julia"] [];
            PERL "perl" "perl" ["pl" "pm"] [] ["perl"] [];
            R "r" "r" ["r" "R"] [] ["Rscript"] [];
            HCL "hcl" "hcl" ["hcl"] [] [] [];
            OCAML "ocaml" "ocaml/ocaml" ["ml"] [] ["ocaml"] [];
            OCAML_INTERFACE "ocaml_interface" "ocaml/ocaml-interface" ["mli"] [] [] [];
            OCAML_TYPE "ocaml_type" "ocaml/ocaml_type" [] [] [] [];
            JSON "json" "json" ["json"] [] [] ["{" "["];
            HTML "html" "html" ["html" "htm"] [] [] ["<!" "<html" "<HTML"];
            CSS "css" "css" ["css"] [] [] [];
            YAML "yaml" "yaml" ["yaml" "yml"] [] [] [];
            TOML "toml" "toml" ["toml"] ["Cargo.lock"] [] [];
            PROTOBUF "protobuf" "protobuf" ["proto"] [] [] [];
            // Older-schema grammar data retained for compatibility roster B. Same families
            // as above, so no extension, basename, interpreter or leading text
            // selects them.
            YAML_V0_5_0 "yaml_v0_5_0" "yaml/v0.5.0" [] [] [] [];
            GO_V0_20_0 "go_v0_20_0" "go/v0.20.0" [] [] [] [];
            JAVASCRIPT_V0_20_1 "javascript_v0_20_1" "javascript/v0.20.1" [] [] [] [];
            TYPESCRIPT_V0_20_3 "typescript_v0_20_3" "typescript/v0.20.3" [] [] [] [];
            TSX_V0_20_3 "tsx_v0_20_3" "tsx/v0.20.3" [] [] [] [];
            PYTHON_V0_20_4 "python_v0_20_4" "python/v0.20.4" [] [] [] [];
        }
    };
}
