module Editor
  class Config
    attr_reader :root
    def initialize(root:, retries: 3)
      @root, @retries = root, retries
    end
    def ready? = @retries.positive?
  end
end
