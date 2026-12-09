use strict;
use warnings;

my $n = 15;

if ($n % 15 == 0) {
    print "FizzBuzz\n";
}
elsif ($n % 5 == 0) {
    print "Buzz\n";
}
elsif ($n % 3 == 0) {
    print "Fizz\n";
}
else {
    print "$n\n";
}

unless ($n > 100) {
    print "small number\n";
}

for (my $i = 0; $i < 5; $i++) {
    next if $i == 2;
    last if $i == 4;
    print "i = $i\n";
}

foreach my $x (1 .. 3) {
    print "x = $x\n";
}

for my $y (reverse 1 .. 3) {
    print "y = $y\n";
}

my $count = 0;
while ($count < 3) {
    $count++;
}

until ($count == 0) {
    $count--;
}

OUTER: for my $a (1 .. 3) {
    for my $b (1 .. 3) {
        next OUTER if $b == 2;
        print "$a,$b\n";
    }
}

print "done\n" if $count == 0;
print "never\n" unless $count == 0;

my $result = $n > 10 ? 'big' : 'small';
my $flag = $n && $count || 0;
my $default = $ENV{HOME} // '/tmp';

do {
    $count++;
} while ($count < 2);
