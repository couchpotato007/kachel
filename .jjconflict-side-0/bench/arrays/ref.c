/* Array loops over 300 000 ints, 60 rounds over the same two arrays: the C reference of bench/arrays/main.kl, the same
 * loops and the same checksum line. The run is timed inside the program (its time goes to stderr in milliseconds), as
 * the Kachel run is; the allocations are inside the timed part too. */
#include <stdbool.h>
#include <stdio.h>
#include <stdlib.h>
#include <time.h>

static double now_ms(void)
{
    struct timespec ts;
    clock_gettime(CLOCK_MONOTONIC, &ts);
    return (double)ts.tv_sec * 1e3 + (double)ts.tv_nsec / 1e6;
}

int main(void)
{
    double start = now_ms();
    /* The sizes are read through volatiles, so that the compiler cannot fold the loops (83-C). */
    volatile long n_input = 300000;
    volatile long rounds_input = 60;
    long n = n_input;
    long rounds = rounds_input;
    long *xs = malloc((size_t)n * sizeof *xs);
    bool *composite = malloc((size_t)n * sizeof *composite);
    if (xs == NULL || composite == NULL) {
        return 1;
    }
    long total = 0;
    for (long r = 0; r < rounds; r++) {
        for (long i = 0; i < n; i++) {
            xs[i] = (i * 7 + 3) % 1000;
        }
        for (long i = 1; i < n; i++) {
            xs[i] = xs[i - 1] + xs[i];
        }
        for (long i = 0; i < n; i++) {
            composite[i] = false;
        }
        long primes = 0;
        for (long i = 2; i < n; i++) {
            if (!composite[i]) {
                primes += 1;
                for (long j = i * i; j < n; j += i) {
                    composite[j] = true;
                }
            }
        }
        total += xs[n - 1] + primes;
    }
    double elapsed = now_ms() - start;
    printf("%ld\n", total);
    fprintf(stderr, "%.6f\n", elapsed);
    free(xs);
    free(composite);
    return 0;
}
