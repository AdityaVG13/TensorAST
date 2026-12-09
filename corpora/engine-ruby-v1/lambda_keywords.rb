formatter = ->(name, width: 12) { name.ljust(width) }
items = ["open", "save"]
items.each { |item| puts formatter.call(item, width: 16) }
