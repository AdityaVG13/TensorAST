package tensorast_test

import (
	"errors"
	"slices"
	"testing"

	tensorast "github.com/AdityaVG13/TensorAST/bindings/go"
)

func TestABIVersions(t *testing.T) {
	t.Parallel()

	if got := tensorast.ABIVersion(); got != 1 {
		t.Errorf("ABIVersion() = %d, want 1", got)
	}
	if got := tensorast.LanguageABIVersion(); got != 15 {
		t.Errorf("LanguageABIVersion() = %d, want 15", got)
	}
}

func TestLanguageRoster(t *testing.T) {
	t.Parallel()

	count := tensorast.LanguageCount()
	if count < 40 {
		t.Fatalf("LanguageCount() = %d, want >= 40", count)
	}

	names := tensorast.LanguageNames()
	if len(names) != count {
		t.Fatalf("len(LanguageNames()) = %d, want %d", len(names), count)
	}

	for _, want := range []string{"go", "rust", "json", "python"} {
		if !slices.Contains(names, want) {
			t.Errorf("LanguageNames() missing %q", want)
		}
	}
}

func TestLanguageNamed(t *testing.T) {
	t.Parallel()

	tests := []struct {
		name          string
		input         string
		wantSelection string
		wantErr       error
	}{
		{name: "go", input: "go", wantSelection: "go"},
		{name: "rust", input: "rust", wantSelection: "rust"},
		{name: "json", input: "json", wantSelection: "json"},
		{name: "unknown", input: "nonexistent-lang-xyz", wantErr: tensorast.ErrUnknownLanguage},
		{name: "empty", input: "", wantErr: tensorast.ErrUnknownLanguage},
	}

	for _, tt := range tests {
		t.Run(tt.name, func(t *testing.T) {
			t.Parallel()

			lang, err := tensorast.LanguageNamed(tt.input)
			if tt.wantErr != nil {
				if !errors.Is(err, tt.wantErr) {
					t.Fatalf("LanguageNamed(%q) err = %v, want %v", tt.input, err, tt.wantErr)
				}
				return
			}
			if err != nil {
				t.Fatalf("LanguageNamed(%q) unexpected error: %v", tt.input, err)
			}
			defer lang.Close()

			if got := lang.SelectionName(); got != tt.wantSelection {
				t.Errorf("SelectionName() = %q, want %q", got, tt.wantSelection)
			}
			if !lang.IsParseable() {
				t.Errorf("IsParseable() = false, want true")
			}
			if got := lang.ABIVersion(); got == 0 {
				t.Errorf("ABIVersion() = 0, want non-zero")
			}
		})
	}
}

func TestLanguageFromPath(t *testing.T) {
	t.Parallel()

	tests := []struct {
		name          string
		path          string
		wantSelection string
		wantErr       error
	}{
		{name: "go file", path: "cmd/app/main.go", wantSelection: "go"},
		{name: "rust file", path: "src/lib.rs", wantSelection: "rust"},
		{name: "json file", path: "config.json", wantSelection: "json"},
		{name: "unknown extension", path: "README.unknownext", wantErr: tensorast.ErrUnknownLanguage},
	}

	for _, tt := range tests {
		t.Run(tt.name, func(t *testing.T) {
			t.Parallel()

			lang, err := tensorast.LanguageFromPath(tt.path)
			if tt.wantErr != nil {
				if !errors.Is(err, tt.wantErr) {
					t.Fatalf("LanguageFromPath(%q) err = %v, want %v", tt.path, err, tt.wantErr)
				}
				return
			}
			if err != nil {
				t.Fatalf("LanguageFromPath(%q) unexpected error: %v", tt.path, err)
			}
			defer lang.Close()

			if got := lang.SelectionName(); got != tt.wantSelection {
				t.Errorf("SelectionName() = %q, want %q", got, tt.wantSelection)
			}
		})
	}
}

func TestLanguageFromSource(t *testing.T) {
	t.Parallel()

	lang, err := tensorast.LanguageFromSource([]byte("#!/usr/bin/env python3\nprint('hi')\n"))
	if err != nil {
		t.Fatalf("LanguageFromSource(python shebang) error: %v", err)
	}
	defer lang.Close()

	if got := lang.SelectionName(); got != "python" {
		t.Errorf("SelectionName() = %q, want %q", got, "python")
	}

	if _, err := tensorast.LanguageFromSource([]byte("plain text without shebang")); !errors.Is(err, tensorast.ErrUnknownLanguage) {
		t.Errorf("LanguageFromSource(plain) err = %v, want ErrUnknownLanguage", err)
	}
}

func TestLanguageFromBytesInvalid(t *testing.T) {
	t.Parallel()

	if _, err := tensorast.LanguageFromBytes([]byte("not a valid tlang artifact")); !errors.Is(err, tensorast.ErrLanguageLoad) {
		t.Errorf("LanguageFromBytes(invalid) err = %v, want ErrLanguageLoad", err)
	}
}

func TestLanguageLoadInstalledMissing(t *testing.T) {
	t.Parallel()

	if _, err := tensorast.LanguageLoadInstalled("nonexistent-installed-lang-xyz"); !errors.Is(err, tensorast.ErrLanguageLoad) {
		t.Errorf("LanguageLoadInstalled(missing) err = %v, want ErrLanguageLoad", err)
	}
}

func TestLanguageQueryPack(t *testing.T) {
	t.Parallel()

	lang, err := tensorast.LanguageNamed("go")
	if err != nil {
		t.Fatalf("LanguageNamed(go): %v", err)
	}
	defer lang.Close()

	tagsQ, ok := lang.QueryPack("tags")
	if !ok || tagsQ == "" {
		t.Errorf("QueryPack(\"tags\") = (%q, %v), want non-empty query", tagsQ, ok)
	}

	if _, ok := lang.QueryPack("nonexistent-pack"); ok {
		t.Errorf("QueryPack(\"nonexistent-pack\") = true, want false")
	}
}

func TestLanguageCloseIdempotent(t *testing.T) {
	t.Parallel()

	lang, err := tensorast.LanguageNamed("json")
	if err != nil {
		t.Fatalf("LanguageNamed(json): %v", err)
	}
	lang.Close()
	lang.Close()

	if got := lang.SelectionName(); got != "" {
		t.Errorf("closed SelectionName() = %q, want empty", got)
	}
	if got := lang.Name(); got != "" {
		t.Errorf("closed Name() = %q, want empty", got)
	}
	if got := lang.ABIVersion(); got != 0 {
		t.Errorf("closed ABIVersion() = %d, want 0", got)
	}
	if lang.IsParseable() {
		t.Errorf("closed IsParseable() = true, want false")
	}
	if _, err := lang.ParseString("[]"); !errors.Is(err, tensorast.ErrClosed) {
		t.Errorf("closed ParseString() err = %v, want ErrClosed", err)
	}
}
