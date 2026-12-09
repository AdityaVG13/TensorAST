package demo

class Widget(val name: String) {
    fun render(): String {
        if (name.isEmpty()) {
            return "empty"
        return "<$name>"
    }

    fun size() = name.length
}
