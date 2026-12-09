provider "aws" {
  region = var.region
}

data "aws_availability_zones" "available" {
  state = "available"
}

data "template_file" "init" {
  template = file("${path.module}/init.tpl")
  vars = {
    hostname = local.name
    port     = 8080
  }
}
