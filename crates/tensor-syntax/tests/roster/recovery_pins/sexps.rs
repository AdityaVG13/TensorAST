//! Frozen reference trees for scanner and recovery edge cases.
use super::recovery_parser;

// ta-oracle-new typescript: after `B | null` the post-union type state
// revisits the head the starting version already opened, so no MISSING
// `;` is tried; without the revisit MISSING `}` is still inserted.
// swift: MISSING `)` comes from the ninth potential-reduction past, beyond
// the error node's past window.
// python (valid input, ta-oracle-new): a shallower line raises no
// unexpected `_dedent` while a bracket closer is valid, nor before a raw
// quote while `string_start` is valid; before `b` it still does. `tr` is
// a 3.14 template-string prefix.
// haskell (ta-oracle-new): a block comment is transparent to the off-side
// measure (the next token's column decides) and keeps the line break
// pending at its end, where the separator lands; a pragma is not
// transparent and still closes the `do`. A haddock block (`{-`, spaces,
// `|` or `^`) nests comments and may run to EOF; `{-\n|` is a comment.
const CASES: &[(&str, &str, &str)] = {
    &[
        (
            "javascript",
            "a=1 //x\n/*t*/\nb",
            concat!(
                "(program (expression_statement (assignment_expression left: (identifier) right: (number))) ",
                "(comment) (comment) (expression_statement (identifier)))"
            ),
        ),
        ("hcl", "@", "(config_file (ERROR (heredoc_identifier)))"),
        (
            "c",
            "x;@",
            "(translation_unit (expression_statement (identifier)) (ERROR (UNEXPECTED '@')))",
        ),
        (
            "swift",
            "f(x() {} z)",
            concat!(
                "(source_file (call_expression (simple_identifier) (call_suffix (value_arguments ",
                "(value_argument value: (call_expression (simple_identifier) (call_suffix (value_arguments) (lambda_literal)))) ",
                "(ERROR (simple_identifier))))))"
            ),
        ),
        (
            "hcl",
            "a=\"foo\" \"bar\"",
            concat!(
                "(config_file (body (attribute (identifier) ",
                "(ERROR (literal_value (string_lit (quoted_template_start) (template_literal) (quoted_template_end)))) ",
                "(expression (literal_value (string_lit (quoted_template_start) (template_literal) (quoted_template_end)))))))"
            ),
        ),
        (
            "haskell",
            "x = 1\n{- | a {- b -} c -}\ny = 2\n{-\n| d -}\n{-  ^ open\n",
            concat!(
                "(haskell declarations: (declarations (bind name: (variable) match: (match ",
                "expression: (literal (integer)))) (haddock) (bind name: (variable) match: ",
                "(match expression: (literal (integer)))) (comment) (haddock)))"
            ),
        ),
        (
            "haskell",
            "x = 1\n{- open\n",
            concat!(
                "(haskell declarations: (declarations (bind name: (variable) match: ",
                "(match expression: (literal (integer)))) (comment)))"
            ),
        ),
        (
            "haskell",
            "f = do\n  a\n{- c -}\n  b\n",
            concat!(
                "(haskell declarations: (declarations (bind name: (variable) match: (match ",
                "expression: (do statement: (exp (variable)) (comment) statement: (exp (variable)))))))"
            ),
        ),
        (
            "haskell",
            "f = do\n  a\n{- c\n-}  b\n",
            concat!(
                "(haskell declarations: (declarations (bind name: (variable) match: (match ",
                "expression: (do statement: (exp (apply function: (variable) (comment) ",
                "argument: (variable))))))))"
            ),
        ),
        (
            "haskell",
            "f = do\n  a\n  {- c -}\nb\n",
            concat!(
                "(haskell declarations: (declarations (bind name: (variable) match: (match ",
                "expression: (do statement: (exp (variable))))) (comment) (top_splice (variable))))"
            ),
        ),
        (
            "haskell",
            "f = do\n  a\n{-# X #-}\n  b\n",
            concat!(
                "(haskell declarations: (declarations (bind name: (variable) match: (match ",
                "expression: (apply function: (do statement: (exp (variable))) (pragma) ",
                "argument: (variable))))))"
            ),
        ),
        (
            "python",
            "def f():\n    x = (\n\"a\")\n    return x\n",
            concat!(
                "(module (function_definition name: (identifier) parameters: (parameters) ",
                "body: (block (expression_statement (assignment left: (identifier) right: ",
                "(parenthesized_expression (string (string_start) (string_content) ",
                "(string_end))))) (return_statement (identifier)))))"
            ),
        ),
        (
            "python",
            "def f():\n    g(a,\nb)\n    return x\n",
            concat!(
                "(module (function_definition name: (identifier) parameters: (parameters) ",
                "body: (block (expression_statement (call function: (identifier) arguments: ",
                "(argument_list (identifier) (identifier)))) (return_statement (identifier)))))"
            ),
        ),
        (
            "python",
            "if a:\n    x = 1 +\n\"a\"\n",
            concat!(
                "(module (if_statement condition: (identifier) consequence: (block ",
                "(expression_statement (assignment left: (identifier) right: (binary_operator ",
                "left: (integer) right: (string (string_start) (string_content) (string_end))))))))"
            ),
        ),
        (
            "python",
            "if a:\n    x = 1 +\nb\n",
            concat!(
                "(module (if_statement condition: (identifier) (ERROR (identifier) (integer)) ",
                "consequence: (block)) (expression_statement (identifier)))"
            ),
        ),
        (
            "python",
            "x = tr\"a{b}\" + rt\"c\"\n",
            concat!(
                "(module (expression_statement (assignment left: (identifier) right: ",
                "(binary_operator left: (string (string_start) (string_content) (interpolation ",
                "expression: (identifier)) (string_end)) right: (string (string_start) ",
                "(string_content) (string_end))))))"
            ),
        ),
        (
            "typescript",
            "type T = B | null\n  <K>(a: A): C\n",
            concat!(
                "(program (type_alias_declaration name: (type_identifier) value: (union_type ",
                "(type_identifier) (ERROR (literal_type (null)) (type_parameters (type_parameter ",
                "name: (type_identifier))) (formal_parameters (required_parameter pattern: ",
                "(identifier) type: (type_annotation (type_identifier))))) (type_identifier))))"
            ),
        ),
        (
            "typescript",
            "interface N {\n  x: null\n  <K>(a: A): C\n}\n",
            concat!(
                "(program (interface_declaration name: (type_identifier) body: (interface_body ",
                "(property_signature name: (property_identifier) type: (type_annotation ",
                "(literal_type (null)))) (MISSING \"}\"))) (ERROR type_parameters: (type_parameters ",
                "(type_parameter name: (type_identifier))) parameters: (formal_parameters ",
                "(required_parameter pattern: (identifier) type: (type_annotation (type_identifier)))) ",
                "return_type: (type_annotation (type_identifier))))"
            ),
        ),
        (
            "swift",
            "struct S {\n    let x: T\n    func f() -> T {\n        0\n        if g((1) {}\n    }\n}\nx = f()\n0\n",
            concat!(
                "(source_file (class_declaration name: (type_identifier) body: (class_body ",
                "(property_declaration (value_binding_pattern) name: (pattern bound_identifier: ",
                "(simple_identifier)) (type_annotation name: (user_type (type_identifier)))) ",
                "(function_declaration name: (simple_identifier) name: (user_type (type_identifier)) ",
                "body: (function_body (statements (integer_literal)) (ERROR (simple_identifier) ",
                "(call_expression (tuple_expression value: (integer_literal)) (call_suffix ",
                "(lambda_literal)))))))) (assignment target: (directly_assignable_expression ",
                "(simple_identifier)) result: (call_expression (simple_identifier) (call_suffix ",
                "(value_arguments)))) (integer_literal))",
            ),
        ),
        (
            "ruby",
            "def f x = X\n  /b/.match? x\nend\n",
            concat!(
                "(program (method name: (identifier) parameters: (method_parameters (optional_parameter ",
                "name: (identifier) value: (constant))) body: (body_statement (call receiver: (regex ",
                "(string_content)) method: (identifier) arguments: (argument_list (identifier))))))",
            ),
        ),
        (
            "swift",
            "f(try x() = y)",
            concat!(
                "(source_file (call_expression (simple_identifier) (call_suffix (value_arguments ",
                "(value_argument value: (assignment target: (directly_assignable_expression ",
                "(try_expression (try_operator) expr: (call_expression (simple_identifier) ",
                "(call_suffix (value_arguments))))) result: (simple_identifier)))))))"
            ),
        ),
        (
            "cpp",
            ";F()",
            concat!(
                "(translation_unit (expression_statement) (expression_statement (call_expression ",
                "function: (identifier) arguments: (argument_list)) (MISSING \";\")))"
            ),
        ),
        (
            "cpp",
            "F(1234567)",
            concat!(
                "(translation_unit (ERROR (call_expression function: (identifier) ",
                "arguments: (argument_list (number_literal)))))"
            ),
        ),
        (
            "cpp",
            "F(12345678)",
            concat!(
                "(translation_unit (expression_statement (call_expression function: (identifier) ",
                "arguments: (argument_list (number_literal))) (MISSING \";\")))"
            ),
        ),
        (
            "swift",
            "(() throws x)",
            "(source_file (ERROR (UNEXPECTED 'x')))",
        ),
        (
            "swift",
            "(() throws 1)",
            "(source_file (tuple_expression value: (tuple_expression (ERROR) value: (integer_literal)) (MISSING \")\")))",
        ),
        (
            "swift",
            "func a(_ i: E.F, _ j: inout G.H {\n}\n",
            concat!(
                "(source_file (function_declaration name: (simple_identifier) (parameter ",
                "external_name: (simple_identifier) name: (simple_identifier) name: (user_type ",
                "(type_identifier) (type_identifier))) (parameter external_name: (simple_identifier) ",
                "name: (simple_identifier) (parameter_modifiers (parameter_modifier)) name: ",
                "(user_type (type_identifier) (type_identifier))) (MISSING \")\") body: ",
                "(function_body)))"
            ),
        ),
    ]
};

#[test]
fn shipped_recovery_matches_frozen_reference_sexps() {
    for &(name, source, want) in CASES {
        let mut parser = recovery_parser(name);
        let tree = parser
            .parse(source, None)
            .expect("malformed syntax produces a tree");
        assert_eq!(tree.root_node().to_sexp(), want, "{name} {source:?}");
    }
}
