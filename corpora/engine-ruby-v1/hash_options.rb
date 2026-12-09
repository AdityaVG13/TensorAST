DEFAULTS = { mode: :read, retries: 3 }.freeze
def options(overrides = {})
  DEFAULTS.merge(overrides).transform_keys(&:to_s)
end
puts options(mode: :write).inspect
