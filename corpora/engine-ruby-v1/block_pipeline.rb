def normalize(names)
  names.reject(&:empty?).map do |name|
    name.strip.downcase
  end.sort.uniq
end
puts normalize(%w[Alpha beta Alpha])
