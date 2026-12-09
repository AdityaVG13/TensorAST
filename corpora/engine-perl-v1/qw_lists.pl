use strict;
use warnings;
use List::Util qw(sum max min first);
use POSIX qw(floor ceil);
use File::Basename qw/basename dirname/;

use constant PI => 3.14159;
use constant {
    DEBUG   => 0,
    VERSION => '1.2.3',
};

my @days = qw(Mon Tue Wed Thu Fri);
my @weekend = qw/Sat Sun/;
my @colors = qw{
    red
    green
    blue
};
my @empty = qw();

my %is_day = map { $_ => 1 } @days;

my $total = sum(1, 2, 3, 4);
my $biggest = max(@days ? (3, 9, 4) : ());
my $found = first { $_ eq 'Wed' } @days;

print "Area: ", PI * 2 ** 2, "\n";
print "Version " . VERSION . "\n" if DEBUG;

my $file = basename('/tmp/report.txt');
my $dir = dirname('/tmp/report.txt');

for my $color (@colors) {
    print "color: $color\n";
}

my @all = (@days, @weekend);
print scalar(@all), " days\n";
print floor(3.7), " ", ceil(3.2), "\n";
