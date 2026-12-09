module TextMatching
  EMAIL = /\A[\w+\-.]+@[a-z\d\-]+(\.[a-z\d\-]+)*\.[a-z]+\z/i
  SLUG = %r{\A[a-z0-9]+(?:-[a-z0-9]+)*\z}
  DATE = %r[(\d{4})-(\d{2})-(\d{2})]x

  module_function

  def email?(value)
    value =~ EMAIL ? true : false
  end

  def slug_for(title)
    title.downcase.gsub(/[^a-z0-9]+/, "-").gsub(/\A-|-\z/, "")
  end

  def parse_date(text)
    return nil unless (m = DATE.match(text))

    year, month, day = m.captures.map(&:to_i)
    { year:, month:, day: }
  end

  def highlight(text, word)
    text.gsub(/\b#{Regexp.escape(word)}\b/) { |hit| "**#{hit}**" }
  end

  def count_words(text)
    text.scan(/\w+/).each_with_object(Hash.new(0)) do |w, acc|
      acc[w.downcase] += 1
    end
  end

  def strip_comments(source)
    source.lines.reject { |l| l =~ /^\s*#/ }.join
  end

  def mismatch?(a, b)
    a !~ /#{b}/
  end

  def ratio(a, b)
    return 0 if b.zero?
    a / b * 100
  end

  def power(base, exp) = base ** exp
end

if __FILE__ == $0
  p TextMatching.email?("a@b.io")
  p TextMatching.slug_for("Hello, World!")
  p TextMatching.ratio(3, 4)
end
