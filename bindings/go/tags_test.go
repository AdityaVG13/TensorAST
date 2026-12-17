package tensorast_test

import (
	"errors"
	"testing"

	tensorast "github.com/AdityaVG13/TensorAST/bindings/go"
)

func TestTreeTagsGo(t *testing.T) {
	t.Parallel()

	lang, err := tensorast.LanguageNamed("go")
	if err != nil {
		t.Fatalf("LanguageNamed(go): %v", err)
	}
	defer lang.Close()

	src := []byte(`package demo

// Runner executes tasks.
type Runner interface {
	Run() error
}

// Compute adds two numbers.
func Compute(a, b int) int {
	return helper(a + b)
}

func helper(v int) int { return v }
`)
	tree, err := lang.Parse(src)
	if err != nil {
		t.Fatalf("Parse: %v", err)
	}
	defer tree.Close()

	res, err := tree.Tags()
	if err != nil {
		t.Fatalf("Tree.Tags(): %v", err)
	}
	if res.HasError {
		t.Errorf("TagsResult.HasError = true, want false")
	}
	if len(res.Tags) == 0 {
		t.Fatalf("expected non-empty tags")
	}

	defs := map[string]bool{}
	for _, tag := range res.Tags {
		if tag.IsDefinition {
			defs[tag.Name(src)] = true
		}
	}
	for _, want := range []string{"Runner", "Compute", "helper"} {
		if !defs[want] {
			t.Errorf("expected definition tag for %q; got defs=%v", want, defs)
		}
	}
}

func TestTagsConfigurationCustom(t *testing.T) {
	t.Parallel()

	lang, err := tensorast.LanguageNamed("go")
	if err != nil {
		t.Fatalf("LanguageNamed(go): %v", err)
	}
	defer lang.Close()

	tagsQ, ok := lang.QueryPack("tags")
	if !ok {
		t.Fatal("go language missing built-in tags query pack")
	}
	localsQ, _ := lang.QueryPack("locals")

	cfg, err := tensorast.NewTagsConfiguration(lang, tagsQ, localsQ)
	if err != nil {
		t.Fatalf("NewTagsConfiguration: %v", err)
	}
	defer cfg.Close()

	src := []byte("package p\nfunc Alpha() { Beta() }\nfunc Beta() {}\n")
	res, err := cfg.Generate(src)
	if err != nil {
		t.Fatalf("Generate: %v", err)
	}
	if res.HasError {
		t.Errorf("HasError = true, want false")
	}
	if len(res.Tags) == 0 {
		t.Fatalf("expected non-empty tags from Generate")
	}

	// Invalid tags query should return ErrTags.
	if _, err := tensorast.NewTagsConfiguration(lang, "(nonexistent_kind_xyz) @name", ""); !errors.Is(err, tensorast.ErrTags) {
		t.Errorf("NewTagsConfiguration(invalid) err = %v, want ErrTags", err)
	}

	cfg.Close()
	cfg.Close()
	if _, err := cfg.Generate(src); !errors.Is(err, tensorast.ErrClosed) {
		t.Errorf("closed Generate() err = %v, want ErrClosed", err)
	}
}
