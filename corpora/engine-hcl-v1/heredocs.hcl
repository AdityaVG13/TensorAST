locals {
  first = <<EOT
plain body ${var.name}
second line
EOT
  second = <<-EOT
    indented body
    with ${local.name}
    EOT
  empty = <<EOT
EOT
  nested = "${f(<<EOT
inner
EOT
)}"
}
