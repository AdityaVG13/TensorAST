def f():
    ifif source[0] == ".":
        match source[1:].strip():
            case "version":
                f()
    else:
        f()
    return False
