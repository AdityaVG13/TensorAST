COMMANDS = %i[open save close].freeze
LABELS = %w[Open Save Close].freeze
def command_label(command)
  index = COMMANDS.index(command.to_sym)
  index ? LABELS[index] : 'Unknown'
end
