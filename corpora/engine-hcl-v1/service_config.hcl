service "api" {
  listen  = "0.0.0.0:8080"
  timeout = "30s"

  tls {
    cert = "${path.module}/cert.pem"
    key  = "${path.module}/key.pem"
  }

  upstream {
    name   = "db"
    errors = <<-EOT
      connect refused
      timeout
    EOT
  }
}
