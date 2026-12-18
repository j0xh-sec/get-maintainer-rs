# SPDX-License-Identifier: GPL-2.0-only
# Records the source lines of scripts/get_maintainer.pl that run, for
# tests/compat/coverage.py. Load with PERL5OPT=-d:LineHits.
package Devel::LineHits;
use strict;
use warnings;

package DB;
my %hits;
sub DB {
    my (undef, $file, $line) = caller;
    $hits{$line} = 1 if $file =~ m{scripts/get_maintainer\.pl\z};
}
END {
    my $out = $ENV{LINEHITS_OUT} or return;
    open(my $fh, '>>', $out) or return;
    print {$fh} map { "$_\n" } keys %hits;
    close($fh);
}
1;
