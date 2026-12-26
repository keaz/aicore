/* Calls the library of library_from_c.aic. */
#include <stdio.h>

long aic_price(long cents);
long aic_total(long pieces, long cents);

int main(void) {
    printf("price %ld\n", aic_price(35));
    printf("total %ld\n", aic_total(3, 35));
    return 0;
}
