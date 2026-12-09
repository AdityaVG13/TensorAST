def greeting(user, count)
  label = user&.name || "guest"
  "Hello #{label}, #{count} files are ready"
end
puts greeting(nil, 4)
