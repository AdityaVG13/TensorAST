module Help
  USAGE = <<~TEXT
    Usage: tool [options] FILE
      -v  verbose
      -q  quiet #{VERSION}

  def self.print_usage
    puts USAGE
  end
end
