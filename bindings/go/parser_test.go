package tensorast_test

import (
	"bytes"
	"errors"
	"sync"
	"testing"
	"time"

	tensorast "github.com/AdityaVG13/TensorAST/bindings/go"
)

func TestParserParseMultipleLanguages(t *testing.T) {
	t.Parallel()

	tests := []struct {
		name     string
		lang     string
		src      string
		wantRoot string
	}{
		{
			name:     "go",
			lang:     "go",
			src:      "package main\nfunc main() { _ = 1 + 2 }\n",
			wantRoot: "source_file",
		},
		{
			name:     "json",
			lang:     "json",
			src:      `{"ok": true, "n": [1, 2, 3]}`,
			wantRoot: "document",
		},
		{
			name:     "rust",
			lang:     "rust",
			src:      "fn main() { let x = 42; }\n",
			wantRoot: "source_file",
		},
		{
			name:     "python",
			lang:     "python",
			src:      "def add(a, b):\n    return a + b\n",
			wantRoot: "module",
		},
	}

	for _, tt := range tests {
		t.Run(tt.name, func(t *testing.T) {
			t.Parallel()

			lang, err := tensorast.LanguageNamed(tt.lang)
			if err != nil {
				t.Fatalf("LanguageNamed(%q): %v", tt.lang, err)
			}
			defer lang.Close()

			p := tensorast.NewParser()
			defer p.Close()

			if err := p.SetLanguage(lang); err != nil {
				t.Fatalf("SetLanguage: %v", err)
			}

			tree, err := p.ParseString(tt.src, nil)
			if err != nil {
				t.Fatalf("ParseString: %v", err)
			}
			defer tree.Close()

			if tree.HasError() {
				t.Errorf("HasError() = true, sexp = %s", tree.RootNode().ToSexp())
			}
			if got := tree.RootNode().Kind(); got != tt.wantRoot {
				t.Errorf("RootNode().Kind() = %q, want %q", got, tt.wantRoot)
			}
		})
	}
}

func TestParserParseWithoutLanguage(t *testing.T) {
	t.Parallel()

	p := tensorast.NewParser()
	defer p.Close()

	if _, err := p.ParseString("package main", nil); !errors.Is(err, tensorast.ErrParseRefused) {
		t.Errorf("Parse without language err = %v, want ErrParseRefused", err)
	}
}

func TestParserIncludedRanges(t *testing.T) {
	t.Parallel()

	lang, err := tensorast.LanguageNamed("json")
	if err != nil {
		t.Fatalf("LanguageNamed(json): %v", err)
	}
	defer lang.Close()

	p := tensorast.NewParser()
	defer p.Close()
	if err := p.SetLanguage(lang); err != nil {
		t.Fatalf("SetLanguage: %v", err)
	}

	// Valid JSON embedded inside non-JSON surrounding text.
	src := []byte("prefix [1, 2] suffix")
	included := []tensorast.Range{{
		StartByte:  7,
		EndByte:    13,
		StartPoint: tensorast.Point{Row: 0, Column: 7},
		EndPoint:   tensorast.Point{Row: 0, Column: 13},
	}}
	if err := p.SetIncludedRanges(included); err != nil {
		t.Fatalf("SetIncludedRanges: %v", err)
	}

	tree, err := p.Parse(src, nil)
	if err != nil {
		t.Fatalf("Parse: %v", err)
	}
	defer tree.Close()

	if tree.HasError() {
		t.Errorf("HasError() = true, sexp = %s", tree.RootNode().ToSexp())
	}

	gotRanges, err := tree.IncludedRanges()
	if err != nil {
		t.Fatalf("IncludedRanges: %v", err)
	}
	if len(gotRanges) != 1 || gotRanges[0].StartByte != 7 || gotRanges[0].EndByte != 13 {
		t.Errorf("IncludedRanges() = %+v, want [7..13]", gotRanges)
	}

	// Overlapping/unordered ranges should be rejected.
	badRanges := []tensorast.Range{
		{StartByte: 10, EndByte: 15, StartPoint: tensorast.Point{Column: 10}, EndPoint: tensorast.Point{Column: 15}},
		{StartByte: 5, EndByte: 12, StartPoint: tensorast.Point{Column: 5}, EndPoint: tensorast.Point{Column: 12}},
	}
	if err := p.SetIncludedRanges(badRanges); !errors.Is(err, tensorast.ErrInvalidRange) {
		t.Errorf("SetIncludedRanges(bad) err = %v, want ErrInvalidRange", err)
	}

	// Clearing ranges works.
	if err := p.SetIncludedRanges(nil); err != nil {
		t.Errorf("SetIncludedRanges(nil): %v", err)
	}
}

func largeGoSource(targetBytes int) []byte {
	var buf bytes.Buffer
	buf.Grow(targetBytes + 64)
	buf.WriteString("package big\n")
	for buf.Len() < targetBytes {
		buf.WriteString("func f(a, b int) int { return (a + b) * (a - b) }\n")
	}
	return buf.Bytes()
}

func TestParserTimeoutAndReset(t *testing.T) {
	t.Parallel()

	lang, err := tensorast.LanguageNamed("go")
	if err != nil {
		t.Fatalf("LanguageNamed(go): %v", err)
	}
	defer lang.Close()

	p := tensorast.NewParser()
	defer p.Close()
	if err := p.SetLanguage(lang); err != nil {
		t.Fatalf("SetLanguage: %v", err)
	}

	bigSrc := largeGoSource(256 * 1024)

	// 1 microsecond timeout on a large file must trigger ErrParseRefused.
	p.SetTimeout(time.Microsecond)
	if _, err := p.Parse(bigSrc, nil); !errors.Is(err, tensorast.ErrParseRefused) {
		t.Fatalf("Parse(1us timeout on 256KB) err = %v, want ErrParseRefused", err)
	}

	// Sub-microsecond positive duration must round up to 1us rather than disabling timeout.
	p.SetTimeout(1 * time.Nanosecond)
	if _, err := p.Parse(bigSrc, nil); !errors.Is(err, tensorast.ErrParseRefused) {
		t.Fatalf("Parse(1ns timeout on 256KB) err = %v, want ErrParseRefused", err)
	}

	// Reset + disabling timeout allows subsequent parse to succeed cleanly.
	p.SetTimeout(0)
	p.Reset()
	tree, err := p.ParseString("package p\nvar x = 1\n", nil)
	if err != nil {
		t.Fatalf("ParseString after Reset: %v", err)
	}
	defer tree.Close()

	if tree.HasError() {
		t.Errorf("HasError() = true, want false")
	}
}

func TestParserRejectsNonUTF8(t *testing.T) {
	t.Parallel()

	lang, err := tensorast.LanguageNamed("go")
	if err != nil {
		t.Fatalf("LanguageNamed(go): %v", err)
	}
	defer lang.Close()

	cases := [][]byte{
		[]byte("package p\n// caf\xe9\nvar xy = 1\n"),
		{0xff, 0xfe, 0xfd},
	}
	for _, src := range cases {
		if _, err := lang.Parse(src); !errors.Is(err, tensorast.ErrInvalidUTF8) {
			t.Errorf("Parse(%q) err = %v, want ErrInvalidUTF8", src, err)
		}
	}
}

func TestParserConcurrentSharedParser(t *testing.T) {
	t.Parallel()

	lang, err := tensorast.LanguageNamed("go")
	if err != nil {
		t.Fatalf("LanguageNamed(go): %v", err)
	}
	defer lang.Close()

	p := tensorast.NewParser()
	defer p.Close()
	if err := p.SetLanguage(lang); err != nil {
		t.Fatalf("SetLanguage: %v", err)
	}

	const workers = 8
	var wg sync.WaitGroup
	wg.Add(workers)
	for i := range workers {
		go func(id int) {
			defer wg.Done()
			for range 15 {
				if id%3 == 0 {
					p.SetTimeout(5 * time.Second)
				}
				tree, err := p.ParseString("package p\nfunc f(x int) int { return x + 1 }\n", nil)
				if err != nil {
					t.Errorf("worker %d Parse: %v", id, err)
					return
				}
				if tree.HasError() {
					t.Errorf("worker %d HasError() = true", id)
				}
				tree.Close()
			}
		}(i)
	}
	wg.Wait()
}

func TestParserCloseAndConcurrentLanguageSharing(t *testing.T) {
	t.Parallel()

	lang, err := tensorast.LanguageNamed("go")
	if err != nil {
		t.Fatalf("LanguageNamed(go): %v", err)
	}
	defer lang.Close()

	const workers = 8
	var wg sync.WaitGroup
	wg.Add(workers)
	for i := range workers {
		go func(id int) {
			defer wg.Done()
			p := tensorast.NewParser()
			defer p.Close()
			if err := p.SetLanguage(lang); err != nil {
				t.Errorf("worker %d SetLanguage: %v", id, err)
				return
			}
			for range 10 {
				tree, err := p.ParseString("package p\nfunc f(x int) int { return x + 1 }\n", nil)
				if err != nil {
					t.Errorf("worker %d Parse: %v", id, err)
					return
				}
				if tree.HasError() {
					t.Errorf("worker %d HasError() = true", id)
				}
				tree.Close()
			}
		}(i)
	}
	wg.Wait()

	p := tensorast.NewParser()
	p.Close()
	p.Close()
	if err := p.SetLanguage(lang); !errors.Is(err, tensorast.ErrClosed) {
		t.Errorf("closed SetLanguage err = %v, want ErrClosed", err)
	}
	if _, err := p.ParseString("package p", nil); !errors.Is(err, tensorast.ErrClosed) {
		t.Errorf("closed Parse err = %v, want ErrClosed", err)
	}
}
