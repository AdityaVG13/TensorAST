def sum_until(limit)
  total = 0
  (1..limit).each do |value|
    next if value.even?
    total += value
    break if total > 100
  end
  total
end
