def label(value)
  case value
  in { name:, files: [first, *rest] }
    "#{name}: #{first} and #{rest.length} more"
  in nil
    "empty"
  else
    value.to_s
  end
end
