use strict;
use warnings;

my $line = "2024-01-15 ERROR something failed";

if ($line =~ /^(\d+)-(\d+)-(\d+)/) {
    my ($year, $month, $day) = ($1, $2, $3);
    print "Date: $year/$month/$day\n";
}

if ($line =~ m/ERROR/i) {
    print "found an error\n";
}

my $word = qr/\b\w+\b/;
my $date = qr{(\d{4})-(\d{2})-(\d{2})};
my $path = m#/usr/local#;

my @words = ($line =~ /(\w+)/g);
my $count = () = $line =~ /o/g;

unless ($line =~ /^\s*$/) {
    print "line is not blank\n";
}

if ($line !~ m{WARN}) {
    print "no warning\n";
}

my $name = "foo_bar";
if ($name =~ m/^[a-z_]+$/) {
    print "valid identifier\n";
}

my $pattern = "fail";
if ($line =~ m/$pattern/) {
    print "matched $pattern\n";
}

while ($line =~ /(\d+)/g) {
    print "number: $1\n";
}

my $ok = $line =~ qr/something/x ? 1 : 0;
