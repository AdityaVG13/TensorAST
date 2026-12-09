class LegacyReport
  HEADER = <<-EOS
    Report generated for #{ENV.fetch("USER", "nobody")}
    ----------------------------------------
  EOS

  FOOTER = <<-'RAW'
    Totals are computed #{lazily}.
  RAW

  def initialize(rows)
    @rows = rows
  end

  def each_row
    return enum_for(:each_row) unless block_given?

    @rows.each_with_index do |row, i|
      yield row, i
    end
  end

  def [](index)
    @rows[index]
  end

  def []=(index, value)
    @rows[index] = value
  end

  def render(**options)
    width = options.fetch(:width, 40)
    lines = [HEADER]
    each_row do |row, i|
      label = row[:label].to_s.ljust(width - 10)
      lines << format("%3d. %s %6.2f", i + 1, label, row[:amount])
    end
    lines << FOOTER
    lines.join("\n")
  end

  def summary(*keys, **opts, &block)
    picked = @rows.map { |r| r.slice(*keys) }
    picked = picked.select(&block) if block
    opts[:sorted] ? picked.sort_by { |r| r.values.first } : picked
  end

  def status_for(total)
    if total > 1000 then :large
    elsif total > 100 then :medium
    else :small
    end
  end

  def to_h
    { :"row-count" => @rows.size, "total": @rows.sum { _1[:amount] } }
  end
end

report = LegacyReport.new([{ label: "Rent", amount: 900.0 }, { label: "Food", amount: 210.5 }])
report[1] = { label: "Groceries", amount: 230.25 }
puts report.render(width: 30)
puts report.status_for(1130)

__END__
This trailing data is ignored by the parser.
