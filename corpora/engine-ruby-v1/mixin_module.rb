module Observable
  def subscribe(&block)
    (@listeners ||= []) << block
  end
  def emit(value)
    @listeners&.each { |listener| listener.call(value) }
  end
end
