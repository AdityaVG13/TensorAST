def first_line(path)
  File.open(path) { |file| file.gets }
rescue Errno::ENOENT => error
  warn error.message
  nil
ensure
  puts "read finished"
end
