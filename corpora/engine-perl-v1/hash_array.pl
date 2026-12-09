use strict;
use warnings;

my @fruits = ('apple', 'banana', 'cherry');
my @numbers = (1 .. 10);
my %color = (
    apple  => 'red',
    banana => 'yellow',
    cherry => 'dark red',
);

push @fruits, 'date';
unshift @fruits, 'apricot';
my $last = pop @fruits;
my $first = shift @fruits;

my $size = scalar @fruits;
my $max_index = $#fruits;

foreach my $fruit (@fruits) {
    print "$fruit is $color{$fruit}\n" if exists $color{$fruit};
}

my @keys = sort keys %color;
my @values = values %color;

while (my ($k, $v) = each %color) {
    print "$k => $v\n";
}

delete $color{banana};

my $aref = [1, 2, 3];
my $href = { one => 1, two => 2 };
my @copy = @{$aref};
my %hcopy = %{$href};

print $aref->[0], "\n";
print $href->{two}, "\n";
print "${aref}[1]\n";

my @matrix = ([1, 2], [3, 4]);
print $matrix[1][0], "\n";

my %nested = (
    list => [1, 2, 3],
    map  => { a => 1 },
);
print $nested{list}->[2], "\n";
print $nested{map}{a}, "\n";

my @slice = @fruits[0, 1];
my $joined = join ', ', @slice;
