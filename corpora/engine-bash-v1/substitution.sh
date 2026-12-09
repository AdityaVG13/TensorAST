name=${USER:-guest}
base=${PWD##*/}
normalized=${name//-/_}
message="${base}:${normalized^^}"
echo "$message"

echo ${missing:+
  first "quoted" tail}
echo ${missing:+ first $name last}
echo ${missing:+ first `printf value` last}
