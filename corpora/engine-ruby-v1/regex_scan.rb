def identifiers(text)
  text.scan(/[a-z_][a-z_0-9]*/i).each_with_object(Hash.new(0)) do |word, counts|
    counts[word] += 1
  end
end
puts identifiers("edit file edit")
