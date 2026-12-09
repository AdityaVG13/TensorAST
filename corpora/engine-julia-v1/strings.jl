name = "world"
plain = "hello"
interp = "hello, $name"
expr = "sum is $(1 + 2) and product is $(3 * 4)"
escaped = "tab\tnewline\nquote\" backslash\\ dollar\$"
unicode = "caf\u00e9 \x41"
empty = ""

multi = """
    This is a multiline string.
    It can contain "quotes" and $name.
    Even ""two"" quotes in a row.
    """

empty_triple = """"""

raw_str = raw"C:\path\to\file $notinterp"
raw_quote = raw"say \"hi\""
regex = r"^\d+\.\d*$"
regex_flags = r"[a-z]+"i
version = v"1.10.0"
bytes = b"\x00\x01"
big = big"123456789012345678901234567890"
md = raw"""
    raw triple with "quotes" and \n kept
    """

joined = string(plain, " ", name)
upper = uppercase(interp)
len = length(multi)
parts = split("a,b,c", ',')
s = 'x'
esc_char = '\''
uni_char = '\u03b1'

println("nested $(uppercase("inner $(name)")) done")
println("array: $([1, 2, 3])")
println(occursin(regex, "123.45"))
