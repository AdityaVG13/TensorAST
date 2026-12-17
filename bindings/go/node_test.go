package tensorast_test

import (
	"strings"
	"testing"

	tensorast "github.com/AdityaVG13/TensorAST/bindings/go"
)

func TestNodeNavigationAndMetadata(t *testing.T) {
	t.Parallel()

	lang, err := tensorast.LanguageNamed("go")
	if err != nil {
		t.Fatalf("LanguageNamed(go): %v", err)
	}
	defer lang.Close()

	src := []byte("package main\n\n// greet greets someone.\nfunc greet(name string) string {\n\treturn name\n}\n")
	tree, err := lang.Parse(src)
	if err != nil {
		t.Fatalf("Parse: %v", err)
	}
	defer tree.Close()

	root := tree.RootNode()
	if root.IsNull() {
		t.Fatal("root is null")
	}
	if root.Kind() != "source_file" || !root.IsNamed() {
		t.Errorf("root = (%q, named=%v), want (source_file, true)", root.Kind(), root.IsNamed())
	}
	if root.StartByte() != 0 || int(root.EndByte()) != len(src) {
		t.Errorf("root ByteRange = [%d, %d), want [0, %d)", root.StartByte(), root.EndByte(), len(src))
	}
	if !root.Parent().IsNull() {
		t.Errorf("root.Parent() should be null")
	}

	// Locate function_declaration among named children.
	var fnNode tensorast.Node
	for i := range root.NamedChildCount() {
		ch := root.NamedChild(i)
		if ch.Kind() == "function_declaration" {
			fnNode = ch
			break
		}
	}
	if fnNode.IsNull() {
		t.Fatalf("function_declaration not found in %s", root.ToSexp())
	}

	if !fnNode.Parent().Equal(root) {
		t.Errorf("fnNode.Parent() != root")
	}
	if fnNode.PrevNamedSibling().IsNull() {
		t.Errorf("fnNode.PrevNamedSibling() should not be null")
	}
	if !fnNode.PrevNamedSibling().NextNamedSibling().Equal(fnNode) {
		t.Errorf("fnNode.PrevNamedSibling().NextNamedSibling() != fnNode")
	}

	nameNode := fnNode.ChildByFieldName("name")
	if nameNode.IsNull() {
		t.Fatalf("ChildByFieldName(\"name\") is null")
	}
	if got := nameNode.Text(src); got != "greet" {
		t.Errorf("nameNode.Text() = %q, want %q", got, "greet")
	}
	if got := nameNode.FieldName(); got != "name" {
		t.Errorf("nameNode.FieldName() = %q, want %q", got, "name")
	}

	// Verify FieldNameForChild matches ChildByFieldName.
	foundNameField := false
	for i := range fnNode.ChildCount() {
		if fnNode.FieldNameForChild(i) == "name" {
			if !fnNode.Child(i).Equal(nameNode) {
				t.Errorf("Child(%d) with field \"name\" != ChildByFieldName(\"name\")", i)
			}
			foundNameField = true
			break
		}
	}
	if !foundNameField {
		t.Errorf("FieldNameForChild never returned \"name\" on function_declaration")
	}

	// Sibling navigation round-trip.
	next := nameNode.NextSibling()
	if next.IsNull() {
		t.Fatalf("nameNode.NextSibling() is null")
	}
	if !next.PrevSibling().Equal(nameNode) {
		t.Errorf("next.PrevSibling() != nameNode")
	}

	// DescendantForByteRange and NamedDescendantForByteRange.
	desc := root.DescendantForByteRange(nameNode.StartByte(), nameNode.EndByte())
	if !desc.Equal(nameNode) {
		t.Errorf("DescendantForByteRange got %q [%d..%d], want %q [%d..%d]",
			desc.Kind(), desc.StartByte(), desc.EndByte(), nameNode.Kind(), nameNode.StartByte(), nameNode.EndByte())
	}
	namedDesc := root.NamedDescendantForByteRange(nameNode.StartByte(), nameNode.EndByte())
	if !namedDesc.Equal(nameNode) {
		t.Errorf("NamedDescendantForByteRange got %q, want %q", namedDesc.Kind(), nameNode.Kind())
	}

	// Out-of-bounds child returns null node.
	if !fnNode.Child(9999).IsNull() {
		t.Errorf("Child(9999) should be null")
	}
	if !fnNode.NamedChild(9999).IsNull() {
		t.Errorf("NamedChild(9999) should be null")
	}

	// S-expression contains function_declaration.
	sexp := fnNode.ToSexp()
	if !strings.Contains(sexp, "function_declaration") {
		t.Errorf("ToSexp() = %q, want function_declaration", sexp)
	}
}

func TestNodeErrorFlags(t *testing.T) {
	t.Parallel()

	lang, err := tensorast.LanguageNamed("json")
	if err != nil {
		t.Fatalf("LanguageNamed(json): %v", err)
	}
	defer lang.Close()

	tree, err := lang.ParseString("[1, , ]")
	if err != nil {
		t.Fatalf("ParseString: %v", err)
	}
	defer tree.Close()

	if !tree.HasError() {
		t.Fatalf("expected HasError() = true for malformed JSON")
	}
	if !tree.RootNode().HasError() {
		t.Errorf("RootNode().HasError() = false, want true")
	}
}

func TestNodeZeroValue(t *testing.T) {
	t.Parallel()

	var zero tensorast.Node
	if !zero.IsNull() {
		t.Errorf("zero.IsNull() = false, want true")
	}
	if zero.Equal(zero) {
		t.Errorf("zero.Equal(zero) = true, want false")
	}
	if zero.Text([]byte("abc")) != "" {
		t.Errorf("zero.Text() != \"\"")
	}
	if !zero.Child(0).IsNull() || !zero.Parent().IsNull() || !zero.NextSibling().IsNull() {
		t.Errorf("navigation on zero Node should return null Node")
	}
}

func TestNodeChildByFieldNameCSharpErrorParity(t *testing.T) {
	t.Parallel()

	lang, err := tensorast.LanguageNamed("csharp")
	if err != nil {
		t.Fatalf("LanguageNamed(csharp): %v", err)
	}
	defer lang.Close()

	// Matches corpora/engine-csharp-malformed-v1/missing_brace.cs
	src := []byte("public class Config {\n    public int Retries() { return 3; }")
	tree, err := lang.Parse(src)
	if err != nil {
		t.Fatalf("Parse: %v", err)
	}
	defer tree.Close()

	errNode := tree.RootNode().Child(0)
	if !errNode.IsError() {
		t.Fatalf("Child(0) = %q (IsError=%v), want ERROR node", errNode.Kind(), errNode.IsError())
	}

	hasNameFieldChild := false
	for i := range errNode.ChildCount() {
		if errNode.Child(i).FieldName() == "name" {
			hasNameFieldChild = true
			break
		}
	}
	if !hasNameFieldChild {
		t.Fatalf("expected ERROR node to have a child with cursor field label \"name\"")
	}
	if got := errNode.ChildByFieldName("name"); !got.IsNull() {
		t.Errorf("ERROR.ChildByFieldName(\"name\") = %q, want null Node (matching core engine)", got.Kind())
	}
}
