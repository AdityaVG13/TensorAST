#!/usr/bin/env perl
use strict;
use warnings;
use Getopt::Long;

my $verbose = 0;
my $output = '-';
my @include;
my %define;

GetOptions(
    'verbose|v'   => \$verbose,
    'output|o=s'  => \$output,
    'include|I=s' => \@include,
    'define|D=s'  => \%define,
    'help|h'      => sub { usage(); exit 0 },
) or usage(1);

sub usage {
    my $code = shift || 0;
    print STDERR <<"USAGE";
usage: $0 [--verbose] [--output FILE] files...
USAGE
    exit $code;
}

sub log_msg {
    my ($level, @parts) = @_;
    return if $level > $verbose;
    my $stamp = localtime;
    print STDERR "[$stamp] ", join(' ', @parts), "\n";
}

die "no input files\n" unless @ARGV;

log_msg(1, "writing to", $output);

for my $file (@ARGV) {
    unless (-f $file) {
        warn "skipping $file: not a file\n";
        next;
    }
    log_msg(2, "reading", $file);
    my $size = -s $file;
    printf "%-30s %8d\n", $file, $size;
}

foreach my $name (sort keys %define) {
    log_msg(1, "define $name=$define{$name}");
}

exit 0;
