#!/bin/sh
# Freeze TAGS/2 oracle transcripts for every roster language whose grammar ships a tags pack.
# Run from the repo root: sh corpora/engine-tags-v1/freeze.sh [SPEC...]
# Corpus rows: inputs are corpora/engine-<spec>-{v1,malformed-v1}/<stem>.<ext> (every input with a
# .ts2); output corpora/engine-tags-v1/<spec>/<suffix>/<stem>.tags.
# Focus rows: inputs are corpora/engine-tags-v1/focus/<spec>/<stem>.<ext>; output
# corpora/engine-tags-v1/focus/<spec>/<stem>.tags. They pin `@doc` text, `#strip!`,
# `#select-adjacent!` and multi-byte `utf16_column_range`, which the tree corpora may not reach.
# <spec>/tags.scm and focus/<spec>/tags.scm are the exact packs frozen (the roster test refuses
# transcripts of an edited pack).
# Oracle: ta-tags-observer (tree-sitter 0.27.1 + tree-sitter-tags 0.27.1, pinned grammars, outside
# the repo), `LANG PACK.scm [--locals LOCALS.scm]`, printing every Tag field. NEW = current pins,
# OLD = `--features old` pins. Every row also records that build in MANIFEST.tsv.
set -eu
O=${TA_ORACLE:-$HOME/Downloads/ts-oracles/ta-oracle}
NEW=$O/target-new/release/ta-tags-observer
OLD=$O/target-old/release/ta-tags-observer
OUT=corpora/engine-tags-v1
# spec  pack (repo-relative tags.scm, the one pack_dirs() selects)  locals (or -)  build  oracle language
ROWS='rust grammars/rust/queries/tags.scm - NEW rust
python grammars/python/queries/tags.scm - NEW python
javascript grammars/javascript/queries/tags.scm grammars/javascript/queries/locals.scm NEW javascript
typescript grammars/typescript/queries/tags.scm grammars/typescript/queries/locals.scm NEW typescript
tsx grammars/tsx/queries/tags.scm grammars/tsx/queries/locals.scm NEW tsx
go grammars/go/queries/tags.scm - NEW go
java grammars/java/queries/tags.scm - NEW java
c grammars/c/queries/tags.scm - NEW c
cpp grammars/cpp/queries/tags.scm - NEW cpp
csharp grammars/c_sharp/queries/tags.scm - NEW c_sharp
ruby grammars/ruby/queries/tags.scm grammars/ruby/queries/locals.scm NEW ruby
php grammars/php/queries/tags.scm - NEW php
swift grammars/swift/queries/tags.scm grammars/swift/queries/locals.scm NEW swift
dart grammars/dart/v0.2.0/queries/tags.scm grammars/dart/v0.2.0/queries/locals.scm NEW dart
moonbit grammars/moonbit/b63ce9169bcd831157f3b79ef8ff9219d305f9d0/queries/tags.scm grammars/moonbit/b63ce9169bcd831157f3b79ef8ff9219d305f9d0/queries/locals.scm NEW moonbit
lua grammars/lua/queries/tags.scm grammars/lua/queries/locals.scm NEW lua
scala grammars/scala/queries/tags.scm grammars/scala/queries/locals.scm NEW scala
elixir grammars/elixir/queries/tags.scm - NEW elixir
r grammars/r/queries/tags.scm grammars/r/queries/locals.scm NEW r
kotlin grammars/kotlin/queries/tags.scm - NEW kotlin
bash grammars/bash/queries/tags.scm - NEW bash
zig grammars/zig/queries/tags.scm - NEW zig
haskell grammars/haskell/queries/tags.scm grammars/haskell/queries/locals.scm NEW haskell
julia grammars/julia/queries/tags.scm - NEW julia
perl grammars/perl/queries/tags.scm - NEW perl
yaml grammars/yaml/queries/tags.scm - OLD yaml
yaml_v0_5_0 grammars/yaml/v0.5.0/queries/tags.scm - OLD yaml
toml grammars/toml/queries/tags.scm - OLD toml
protobuf grammars/protobuf/queries/tags.scm - NEW protobuf
ocaml grammars/ocaml/v0.26.0/queries/tags.scm grammars/ocaml/v0.26.0/queries/locals.scm OLD ocaml
ocaml_interface grammars/ocaml/v0.26.0/queries/tags.scm grammars/ocaml/v0.26.0/queries/locals.scm OLD ocaml_interface
ocaml_type grammars/ocaml/v0.26.0/queries/tags.scm grammars/ocaml/v0.26.0/queries/locals.scm OLD ocaml_type
go_v0_20_0 grammars/go/v0.20.0/queries/tags.scm - OLD go
javascript_v0_20_1 grammars/javascript/v0.20.1/queries/tags.scm grammars/javascript/v0.20.1/queries/locals.scm OLD javascript
typescript_v0_20_3 grammars/typescript/v0.20.3/queries/tags.scm grammars/typescript/v0.20.3/queries/locals.scm OLD typescript
tsx_v0_20_3 grammars/tsx/v0.20.3/queries/tags.scm - OLD tsx
python_v0_20_4 grammars/python/v0.20.4/queries/tags.scm - OLD python
css grammars/css/queries/tags.scm - OLD css
hcl grammars/hcl/queries/tags.scm - NEW hcl'
# spec  pack (the grammar's tags.scm this focus dir freezes)  locals (or -)  build  oracle language
FOCUS='go grammars/go/queries/tags.scm - NEW go
ruby grammars/ruby/queries/tags.scm grammars/ruby/queries/locals.scm NEW ruby
javascript grammars/javascript/queries/tags.scm grammars/javascript/queries/locals.scm NEW javascript
ocaml grammars/ocaml/v0.26.0/queries/tags.scm grammars/ocaml/v0.26.0/queries/locals.scm OLD ocaml
moonbit grammars/moonbit/b63ce9169bcd831157f3b79ef8ff9219d305f9d0/queries/tags.scm grammars/moonbit/b63ce9169bcd831157f3b79ef8ff9219d305f9d0/queries/locals.scm NEW moonbit
lua grammars/lua/queries/tags.scm grammars/lua/queries/locals.scm NEW lua
typescript grammars/typescript/queries/tags.scm grammars/typescript/queries/locals.scm NEW typescript
rust grammars/rust/queries/tags.scm - NEW rust
python grammars/python/queries/tags.scm - NEW python
css grammars/css/queries/tags.scm - OLD css
hcl grammars/hcl/queries/tags.scm - NEW hcl'
sha() { shasum -a 256 "$1" | cut -d' ' -f1; }
[ -f $OUT/MANIFEST.tsv ] || printf 'spec\tsuffix\tstem\tinput\tinput_sha256\tpack_sha256\ttags_sha256\toracle\n' > $OUT/MANIFEST.tsv
# Transcript one input: spec suffix stem pack locals input build lang
freeze() {
  bin=$NEW; [ "$7" = OLD ] && bin=$OLD
  tags=$OUT/$1/$2/$3.tags
  if [ "$5" = - ]; then
    "$bin" "$8" "$4" < "$6" > "$tags"
  else
    "$bin" "$8" "$4" --locals "$5" < "$6" > "$tags"
  fi
}
echo "$ROWS" | while read -r spec pack locals build lang; do
  [ -n "$spec" ] || continue
  if [ $# -gt 0 ]; then case " $* " in *" $spec "*) ;; *) continue ;; esac; fi
  grep -v "^$spec	" $OUT/MANIFEST.tsv > $OUT/MANIFEST.tmp && mv $OUT/MANIFEST.tmp $OUT/MANIFEST.tsv
  mkdir -p "$OUT/$spec" && cp "$pack" "$OUT/$spec/tags.scm"
  [ "$locals" = - ] || cp "$locals" "$OUT/$spec/locals.scm"
  for suffix in v1 malformed-v1; do
    dir=corpora/engine-$spec-$suffix
    [ -d "$dir" ] || continue
    mkdir -p "$OUT/$spec/$suffix"
    for input in "$dir"/*; do
      stem=$(basename "${input%.*}")
      case "$input" in *.ts2|*.md|*.tsv) continue ;; esac
      [ -f "$dir/$stem.ts2" ] || continue
      freeze "$spec" "$suffix" "$stem" "$pack" "$locals" "$input" "$build" "$lang"
      printf '%s\t%s\t%s\t%s\t%s\t%s\t%s\t%s\n' "$spec" "$suffix" "$stem" "$input" "$(sha "$input")" \
        "$(sha "$pack")" "$(sha "$OUT/$spec/$suffix/$stem.tags")" \
        "ta-tags-observer $build $lang tree-sitter-tags 0.27.1 TAGS/2" >> $OUT/MANIFEST.tsv
    done
  done
done
echo "$FOCUS" | while read -r spec pack locals build lang; do
  [ -n "$spec" ] || continue
  if [ $# -gt 0 ]; then case " $* " in *" $spec "*) ;; *) continue ;; esac; fi
  dir=$OUT/focus/$spec
  [ -d "$dir" ] || continue
  bin=$NEW; [ "$build" = OLD ] && bin=$OLD
  cp "$pack" "$dir/tags.scm"
  [ "$locals" = - ] || cp "$locals" "$dir/locals.scm"
  grep -v "^$spec	focus	" $OUT/MANIFEST.tsv > $OUT/MANIFEST.tmp && mv $OUT/MANIFEST.tmp $OUT/MANIFEST.tsv
  for input in "$dir"/*; do
    case "$input" in *.scm|*.tags|*.md|*.tsv) continue ;; esac
    [ -f "$input" ] || continue
    stem=$(basename "${input%.*}")
    if [ "$locals" = - ]; then
      "$bin" "$lang" "$dir/tags.scm" < "$input" > "$dir/$stem.tags"
    else
      "$bin" "$lang" "$dir/tags.scm" --locals "$locals" < "$input" > "$dir/$stem.tags"
    fi
    printf '%s\t%s\t%s\t%s\t%s\t%s\t%s\t%s\n' "$spec" "focus" "$stem" "$input" "$(sha "$input")" \
      "$(sha "$dir/tags.scm")" "$(sha "$dir/$stem.tags")" \
      "ta-tags-observer $build $lang tree-sitter-tags 0.27.1 TAGS/2" >> $OUT/MANIFEST.tsv
  done
done
{ head -1 $OUT/MANIFEST.tsv; tail -n +2 $OUT/MANIFEST.tsv | sort; } > $OUT/MANIFEST.tmp && mv $OUT/MANIFEST.tmp $OUT/MANIFEST.tsv
