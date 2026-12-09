struct Point {
    double x{}, y{};
    Point operator+(const Point &other) const { return {x + other.x, y + other.y}; }
    bool operator==(const Point &other) const = default;
};
Point origin() { return Point{.x = 0, .y = 0}; }
