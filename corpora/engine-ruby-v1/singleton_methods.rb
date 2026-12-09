class Registry
  @entries = {}
  class << self
    def register(name, value)
      @entries[name] = value
    end
    def fetch(name) = @entries.fetch(name)
  end
end
