local outer = 1
function helper() end
function top()
  local inner = 2
  inner()
  helper()
  undefinedGlobal()
  return outer
end
