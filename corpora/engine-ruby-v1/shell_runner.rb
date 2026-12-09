# frozen_string_literal: true

require "open3"
require "shellwords"

=begin
ShellRunner wraps small command invocations used by the
release tooling. It keeps a log of everything it ran.
=end
class ShellRunner
  attr_reader :log

  def initialize(dry_run: false, env: {})
    @dry_run = dry_run
    @env = env
    @log = []
  end

  def git_sha
    `git rev-parse --short HEAD`.strip
  end

  def current_branch
    %x(git rev-parse --abbrev-ref HEAD).chomp
  end

  def list_files(dir)
    %x{ls -1 #{Shellwords.escape(dir)}}.split("\n")
  end

  def run(*argv, chdir: Dir.pwd)
    cmd = argv.shelljoin
    @log << "#{chdir}$ #{cmd}"
    return "" if @dry_run

    out, err, status = Open3.capture3(@env, cmd, chdir: chdir)
    raise CommandError, "#@dry_run #{cmd}: #{err}" unless status.success?

    out
  rescue Errno::ENOENT => e
    warn "missing binary: #{e.message}"
    nil
  end

  def tag!(version)
    message = %Q(Release #{version} from #{current_branch})
    run("git", "tag", "-a", "v#{version}", "-m", message)
  end

  def banner
    %q(Shell runner: no 'interpolation' #{here})
  end

  def verbose? = @env.fetch("VERBOSE", "0") != "0"

  class CommandError < StandardError; end
end

runner = ShellRunner.new(dry_run: ARGV.include?("--dry-run"))
puts runner.verbose? ? "verbose mode" : "quiet mode"
puts runner.git_sha unless runner.log.any?
