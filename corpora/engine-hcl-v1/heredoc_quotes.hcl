a = <<-EOF
    %{~if c~}
      "foo"
    %{~endif~}
	EOF
b = "x${y}"
