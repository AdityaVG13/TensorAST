package Animal;

use strict;
use warnings;

sub new {
    my ($class, %args) = @_;
    my $self = bless { name => $args{name}, sound => 'generic' }, $class;
    $self->init(%args);
    return $self;
}

sub init { return }

sub speak {
    my $self = shift;
    printf "%s says %s\n", $self->{name}, $self->sound;
}

sub sound {
    my $self = shift;
    return $self->{sound};
}

package Dog;

use parent -norequire, 'Animal';

sub init {
    my ($self, %args) = @_;
    $self->{tricks} = $args{tricks} || [];
    return;
}

sub sound { 'Woof' }

sub tricks {
    my $self = shift;
    return @{ $self->{tricks} };
}

sub speak {
    my $self = shift;
    $self->SUPER::speak();
    print "  (wags tail)\n";
}

package main;

my $dog = Dog->new(name => 'Rex', tricks => ['sit', 'roll']);
$dog->speak;
print join(', ', $dog->tricks), "\n";
print ref($dog), "\n";
print "is an animal\n" if $dog->isa('Animal');
print "can speak\n" if $dog->can('speak');

1;
