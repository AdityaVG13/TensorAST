use strict;
use warnings;

my @records = (
    { name => 'Widget', price => 9.99,  qty => 3 },
    { name => 'Gadget', price => 24.5,  qty => 1 },
    { name => 'Doohickey', price => 0.75, qty => 12 },
);

my $line = '=' x 40;
print "$line\n";
printf "%-12s %8s %5s %10s\n", 'Item', 'Price', 'Qty', 'Total';
print "$line\n";

my $grand = 0;
foreach my $r (@records) {
    my $total = $r->{price} * $r->{qty};
    $grand += $total;
    printf "%-12s %8.2f %5d %10.2f\n", $r->{name}, $r->{price}, $r->{qty}, $total;
}

print "$line\n";
printf "%-27s %10.2f\n", 'Grand total', $grand;

my @expensive = grep { $_->{price} > 5 } @records;
my @names = map { uc $_->{name} } @expensive;
print "Expensive: @names\n";

my $report = join "\n", map { "$_->{name}: $_->{qty}" } @records;
print $report, "\n";

my %by_name = map { $_->{name} => $_ } @records;
if (my $item = $by_name{Gadget}) {
    print "Gadget costs $item->{price}\n";
}

my $tax_rate = 0.08;
my $with_tax = $grand * (1 + $tax_rate);
print "With tax: ", sprintf('%.2f', $with_tax), "\n";
