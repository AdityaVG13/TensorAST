use strict;
use warnings;

sub make_counter {
    my $count = shift // 0;
    return sub {
        return $count++;
    };
}

my $c = make_counter(5);
print $c->(), "\n";
print $c->(), "\n";

my @nums = (1 .. 10);
my @squares = map { $_ * $_ } @nums;
my @evens = grep { $_ % 2 == 0 } @nums;
my @sorted = sort { $b <=> $a } @nums;
my @names = sort { lc($a) cmp lc($b) } ('bob', 'Alice', 'carol');

my $sum = 0;
$sum += $_ for @nums;

my %dispatch = (
    add => sub { $_[0] + $_[1] },
    sub => sub { $_[0] - $_[1] },
    mul => sub { my ($x, $y) = @_; return $x * $y },
);

foreach my $op (sort keys %dispatch) {
    my $r = $dispatch{$op}->(6, 3);
    print "$op: $r\n";
}

sub apply_twice {
    my ($f, $x) = @_;
    return $f->($f->($x));
}

my $double = sub { return 2 * shift };
print apply_twice($double, 3), "\n";

my @pairs = map { [$_, $_ * 2] } @nums;
my %lookup = map { $_ => 1 } @names;

my $total = 0;
foreach my $p (@pairs) {
    $total += $p->[1];
}
print "total: $total\n";
