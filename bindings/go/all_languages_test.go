package tensorast_test

import (
	"errors"
	"slices"
	"testing"

	tensorast "github.com/AdityaVG13/TensorAST/bindings/go"
)

func TestAllLanguagesParseQueryPacksAndTags(t *testing.T) {
	t.Parallel()

	names := tensorast.LanguageNames()
	if len(names) < 40 {
		t.Fatalf("LanguageNames() count = %d, want >= 40", len(names))
	}

	// Ensure languages whose highlight packs require regex compiler support are present.
	for _, must := range []string{"ruby", "swift", "moonbit", "ocaml", "ocaml_interface", "ocaml_type"} {
		if !slices.Contains(names, must) {
			t.Errorf("LanguageNames() missing expected language %q", must)
		}
	}

	packNames := []string{"highlights", "locals", "tags", "folds", "injections", "indents"}
	knownBrokenTagsPacks := map[string]bool{
		"csharp": true, // upstream tensor-syntax core pack has invalid @module capture
		"swift":  true, // upstream tensor-syntax core tags/locals packs fail TagsConfiguration
	}

	for _, name := range names {
		t.Run(name, func(t *testing.T) {
			t.Parallel()

			lang, err := tensorast.LanguageNamed(name)
			if err != nil {
				t.Fatalf("LanguageNamed(%q): %v", name, err)
			}
			defer lang.Close()

			if !lang.IsParseable() {
				t.Fatalf("%q: IsParseable() = false", name)
			}

			tree, err := lang.Parse([]byte("\n"))
			if err != nil {
				t.Fatalf("%q: Parse: %v", name, err)
			}
			defer tree.Close()

			if tree.RootNode().IsNull() {
				t.Fatalf("%q: RootNode() is null", name)
			}

			for _, pack := range packNames {
				qSrc, ok := lang.QueryPack(pack)
				if !ok || qSrc == "" {
					continue
				}
				q, err := tensorast.NewQuery(lang, qSrc)
				if err != nil {
					t.Errorf("%q: NewQuery(pack=%q) failed: %v", name, pack, err)
					continue
				}
				q.Close()
			}

			if _, hasTags := lang.QueryPack("tags"); hasTags {
				_, err := tree.Tags()
				if knownBrokenTagsPacks[name] {
					if err != nil && !errors.Is(err, tensorast.ErrTags) {
						t.Errorf("%q: Tree.Tags() err = %v, want ErrTags (or nil if fixed upstream)", name, err)
					}
				} else if err != nil {
					t.Errorf("%q: Tree.Tags() failed: %v", name, err)
				}
			}
		})
	}
}

func TestRegexAlternationPredicate(t *testing.T) {
	t.Parallel()

	lang, err := tensorast.LanguageNamed("go")
	if err != nil {
		t.Fatalf("LanguageNamed(go): %v", err)
	}
	defer lang.Close()

	q, err := tensorast.NewQuery(lang, `((identifier) @id (#match? @id "^(foo|bar)baz$"))`)
	if err != nil {
		t.Fatalf("NewQuery(regex alternation): %v", err)
	}
	defer q.Close()

	src := []byte("package p\nvar foobaz = 1\nvar barbaz = 2\nvar quxbaz = 3\n")
	tree, err := lang.Parse(src)
	if err != nil {
		t.Fatalf("Parse: %v", err)
	}
	defer tree.Close()

	res, err := q.Exec(tree, nil)
	if err != nil {
		t.Fatalf("Exec: %v", err)
	}
	var got []string
	for _, m := range res.Matches {
		for _, c := range m.Captures {
			got = append(got, c.Node.Text(src))
		}
	}
	want := []string{"foobaz", "barbaz"}
	if !slices.Equal(got, want) {
		t.Errorf("regex captures = %v, want %v", got, want)
	}
}
