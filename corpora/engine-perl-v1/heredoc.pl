use strict;
use warnings;

my $name = "World";
my $count = 3;

print <<EOF;
Hello, $name!
You have $count new messages.
\tIndented with a tab.
EOF

my $raw = <<'RAW';
No $interpolation in here.
Backslashes \n stay literal.
RAW

my $quoted = <<"END";
Dear $name,
  Thanks for writing.
END

my $sql = <<SQL;
SELECT id, name
FROM users
WHERE name = '$name'
SQL

sub usage {
    print <<USAGE;
Usage: $0 [options]
  --help     show help
  --verbose  more output
USAGE
    return;
}

my %templates = (header => <<HEAD);
<html><title>$name</title>
HEAD

print $raw, $quoted, $sql;
usage();
