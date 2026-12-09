class Order
  STATES = %i[pending paid shipped delivered cancelled].freeze
  TRANSITIONS = {
    pending: %i[paid cancelled],
    paid: %i[shipped cancelled],
    shipped: [:delivered],
  }.freeze

  class InvalidTransition < StandardError
    def initialize(from, to)
      super("cannot go from #{from} to #{to}")
    end
  end

  attr_reader :state, :history

  def initialize
    @state = :pending
    @history = []
  end

  STATES.each do |name|
    define_method(:"#{name}?") { @state == name }
  end

  def transition_to!(target)
    allowed = TRANSITIONS.fetch(@state, [])
    raise InvalidTransition.new(@state, target) unless allowed.include?(target)

    @history.push([@state, target, Time.now])
    @state = target
    self
  end

  def try_transition(target)
    transition_to!(target)
    true
  rescue InvalidTransition => error
    warn error.message
    false
  ensure
    @history.compact!
  end

  def describe
    case @state
    when :pending, :paid then "in progress"
    when :shipped then "on the way"
    when :delivered then "done"
    else "stopped"
    end
  end

  def elapsed
    return 0 if @history.size < 2

    first, *, last = @history
    last[2] - first[2]
  end

  def each_step(...)
    @history.each(...)
  end
end

order = Order.new
order.transition_to!(:paid).transition_to!(:shipped)
puts order.describe
puts order.try_transition(:pending)
puts order.shipped? ? "shipped" : "not shipped"
order.each_step { |from, to, _| puts "#{from} -> #{to}" }
