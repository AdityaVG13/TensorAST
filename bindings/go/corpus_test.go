package tensorast_test

import (
	"bytes"
	"io/fs"
	"os"
	"path/filepath"
	"strings"
	"testing"
	"time"

	tensorast "github.com/AdityaVG13/TensorAST/bindings/go"
)

// TestCorpus is an opt-in end-to-end validation test over any local directory
// of Go source files specified via TENSOR_GO_CORPUS_DIR. When unset, the test
// skips cleanly.
func TestCorpus(t *testing.T) {
	corpusDir := os.Getenv("TENSOR_GO_CORPUS_DIR")
	if corpusDir == "" {
		t.Skip("TENSOR_GO_CORPUS_DIR is not set; skipping opt-in corpus test")
	}

	var files []string
	err := filepath.WalkDir(corpusDir, func(path string, d fs.DirEntry, err error) error {
		if err != nil {
			return err
		}
		if d.IsDir() {
			name := d.Name()
			if name == ".git" || name == "vendor" || name == "node_modules" {
				return filepath.SkipDir
			}
			return nil
		}
		if strings.HasSuffix(d.Name(), ".go") {
			files = append(files, path)
		}
		return nil
	})
	if err != nil {
		t.Fatalf("walk corpus dir: %v", err)
	}
	if len(files) == 0 {
		t.Fatalf("no .go files found in TENSOR_GO_CORPUS_DIR")
	}

	lang, err := tensorast.LanguageNamed("go")
	if err != nil {
		t.Fatalf("LanguageNamed(go): %v", err)
	}
	defer lang.Close()

	parser := tensorast.NewParser()
	defer parser.Close()
	if err := parser.SetLanguage(lang); err != nil {
		t.Fatalf("SetLanguage: %v", err)
	}

	declQuery, err := tensorast.NewQuery(lang, `
(function_declaration name: (identifier) @fn)
(method_declaration name: (field_identifier) @method)
(type_spec name: (type_identifier) @type)
`)
	if err != nil {
		t.Fatalf("NewQuery: %v", err)
	}
	defer declQuery.Close()

	var (
		totalBytes   int64
		totalNodes   int64
		totalMatches int64
		totalTags    int64
		totalDefTags int64
		errorFiles   int
		reparseCount int
		parseDur     time.Duration
		walkDur      time.Duration
		queryDur     time.Duration
		tagsDur      time.Duration
		reparseDur   time.Duration
	)

	for _, path := range files {
		src, err := os.ReadFile(path)
		if err != nil {
			t.Fatalf("read file: %v", err)
		}
		totalBytes += int64(len(src))

		t0 := time.Now()
		tree, err := parser.Parse(src, nil)
		parseDur += time.Since(t0)
		if err != nil {
			t.Fatalf("Parse failed: %v", err)
		}

		if tree.HasError() {
			errorFiles++
		}

		// 1. Walk with pure-Go TreeCursor.
		tWalk := time.Now()
		cur := tree.Walk()
		if !cur.Node().IsNull() {
			for {
				totalNodes++
				if cur.GotoFirstChild() {
					continue
				}
				if cur.GotoNextSibling() {
					continue
				}
				done := false
				for {
					if !cur.GotoParent() {
						done = true
						break
					}
					if cur.GotoNextSibling() {
						break
					}
				}
				if done {
					break
				}
			}
		}
		walkDur += time.Since(tWalk)

		// 2. Run batch S-expression query.
		tQuery := time.Now()
		qRes, err := declQuery.Exec(tree, nil)
		queryDur += time.Since(tQuery)
		if err != nil {
			tree.Close()
			t.Fatalf("Query.Exec failed: %v", err)
		}
		totalMatches += int64(len(qRes.Matches))

		// 3. Extract symbol tags.
		tTags := time.Now()
		tagsRes, err := tree.Tags()
		tagsDur += time.Since(tTags)
		if err != nil {
			tree.Close()
			t.Fatalf("Tree.Tags failed: %v", err)
		}
		totalTags += int64(len(tagsRes.Tags))
		for _, tag := range tagsRes.Tags {
			if tag.IsDefinition {
				totalDefTags++
			}
		}

		// 4. Exercise incremental Edit + Reparse + ChangedRanges on a sample of files.
		if reparseCount < 25 && len(src) > 0 {
			comment := []byte("\n// incremental edit check\n")
			edited := make([]byte, len(src)+len(comment))
			copy(edited, src)
			copy(edited[len(src):], comment)

			lines := uint32(bytes.Count(src, []byte{'\n'}))
			lastNL := bytes.LastIndexByte(src, '\n')
			endCol := uint32(len(src) - lastNL - 1)

			tReparse := time.Now()
			tree.Edit(tensorast.InputEdit{
				StartByte:   uint32(len(src)),
				OldEndByte:  uint32(len(src)),
				NewEndByte:  uint32(len(edited)),
				StartPoint:  tensorast.Point{Row: lines, Column: endCol},
				OldEndPoint: tensorast.Point{Row: lines, Column: endCol},
				NewEndPoint: tensorast.Point{Row: lines + 2, Column: 0},
			})
			reparsed, err := tree.Reparse(edited)
			if err != nil {
				tree.Close()
				t.Fatalf("Reparse failed: %v", err)
			}
			if _, err := tree.ChangedRanges(reparsed); err != nil {
				reparsed.Close()
				tree.Close()
				t.Fatalf("ChangedRanges failed: %v", err)
			}
			reparseDur += time.Since(tReparse)
			reparsed.Close()
			reparseCount++
		}

		tree.Close()
	}

	mb := float64(totalBytes) / (1024 * 1024)
	parseMBs := 0.0
	if parseDur > 0 {
		parseMBs = mb / parseDur.Seconds()
	}

	t.Logf("Corpus summary: files=%d bytes=%d (%.2f MiB) error_files=%d nodes=%d query_matches=%d tags=%d (defs=%d) reparses=%d",
		len(files), totalBytes, mb, errorFiles, totalNodes, totalMatches, totalTags, totalDefTags, reparseCount)
	t.Logf("Timings: parse=%v (%.2f MiB/s) walk=%v query=%v tags=%v reparse=%v",
		parseDur.Round(time.Millisecond), parseMBs,
		walkDur.Round(time.Millisecond),
		queryDur.Round(time.Millisecond),
		tagsDur.Round(time.Millisecond),
		reparseDur.Round(time.Millisecond))

	if errorFiles > 0 {
		t.Errorf("expected 0 parse-error files in valid Go corpus, got %d/%d", errorFiles, len(files))
	}
}
