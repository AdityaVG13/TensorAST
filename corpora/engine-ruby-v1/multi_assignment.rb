def split_path(path)
  directory, _, file = path.rpartition('/')
  stem, *extensions = file.split('.')
  { directory: directory, stem: stem, extensions: extensions }
end
