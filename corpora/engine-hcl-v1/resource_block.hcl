resource "aws_instance" "web" {
  ami           = data.aws_ami.latest.id
  instance_type = "t3.micro"
  count         = var.instances
  tags = {
    Name        = "web-${count.index}"
    Environment = var.environment
  }
}
