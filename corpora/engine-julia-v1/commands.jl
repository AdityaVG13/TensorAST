# Command literals
files = `ls -la`
dir = "/tmp"
listing = `ls $dir`
multi = `echo $(dir) and more`
escaped = `echo \`quoted\``
triple = ```
    echo multi line command
    ```

run(`echo hello`)
out = read(`git status --short`, String)
pipeline_cmd = pipeline(`cat file.txt`, `grep foo`)

function git_branch()
    strip(read(`git rev-parse --abbrev-ref HEAD`, String))
end

macro mycmd_cmd(s)
    return s
end

custom = mycmd`raw $text stays`
custom_triple = mycmd```
    raw triple $text
    ```

for c in (`true`, `false`)
    success(c) && println(c)
end
