package tensorast_test

import (
	"fmt"
	"log"

	tensorast "github.com/AdityaVG13/TensorAST/bindings/go"
)

func ExampleLanguageNamed() {
	lang, err := tensorast.LanguageNamed("json")
	if err != nil {
		log.Fatal(err)
	}
	defer lang.Close()

	tree, err := lang.ParseString("[1, true]")
	if err != nil {
		log.Fatal(err)
	}
	defer tree.Close()

	fmt.Println(tree.RootNode().ToSexp())
	// Output: (document (array (number) (true)))
}

func ExampleQuery_Exec() {
	lang, err := tensorast.LanguageNamed("go")
	if err != nil {
		log.Fatal(err)
	}
	defer lang.Close()

	src := []byte("package main\nfunc hello() {}\n")
	tree, err := lang.Parse(src)
	if err != nil {
		log.Fatal(err)
	}
	defer tree.Close()

	q, err := tensorast.NewQuery(lang, "(function_declaration name: (identifier) @fn)")
	if err != nil {
		log.Fatal(err)
	}
	defer q.Close()

	res, err := q.Exec(tree, nil)
	if err != nil {
		log.Fatal(err)
	}
	for _, m := range res.Matches {
		for _, c := range m.Captures {
			fmt.Printf("%s=%s\n", c.Name, c.Node.Text(src))
		}
	}
	// Output: fn=hello
}
