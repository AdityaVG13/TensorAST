module Net
  class RetryPolicy
    DEFAULTS = { attempts: 3, base_delay: 0.25, max_delay: 4.0 }.freeze

    def self.call(**overrides, &work)
      new(**DEFAULTS.merge(overrides)).run(&work)
    end

    def initialize(attempts:, base_delay:, max_delay:)
      @attempts = attempts
      @base_delay = base_delay
      @max_delay = max_delay
    end

    def run
      tries = 0
      begin
        tries += 1
        yield tries
      rescue Timeout::Error, IOError => e
        raise if tries >= @attempts

        sleep(delay_for(tries))
        retry
      end
    end

    private

    def delay_for(tries)
      jitter = rand * @base_delay
      [@base_delay * 2 ** (tries - 1) + jitter, @max_delay].min
    end
  end
end

counter = 0
result = Net::RetryPolicy.call(attempts: 5) do |n|
  counter += 1
  raise IOError, "flaky" if n < 3
  "ok after #{n}"
end

puts result
puts counter unless counter.zero?
until counter <= 0
  counter -= 1
end
puts [1, 2, 3].sum { |x| x * -1 }
puts -counter.abs
puts(counter > 0 ? :positive : counter.zero? ? :zero : :negative)
