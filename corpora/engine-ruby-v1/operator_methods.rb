class Point
  attr_reader :x, :y
  def initialize(x, y)
    @x, @y = x, y
  end
  def +(other) = Point.new(x + other.x, y + other.y)
  def ==(other) = other.is_a?(Point) && x == other.x && y == other.y
end
