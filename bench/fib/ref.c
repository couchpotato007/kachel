/* Naive recursive Fibonacci, the C reference of bench/fib/main.kl: the same algorithm and the same checksum line.
 * The run is timed inside the program (its time goes to stderr in milliseconds), as the Kachel run is. */
#include <stdio.h>
#include <time.h>

static double now_ms(void)
{
    struct timespec ts;
    clock_gettime(CLOCK_MONOTONIC, &ts);
    return (double)ts.tv_sec * 1e3 + (double)ts.tv_nsec / 1e6;
}

static long fib(long n)
{
    if (n < 2) {
        return n;
    }
    return fib(n - 1) + fib(n - 2);
}

int main(void)
{
    double start = now_ms();
    /* The input is read through a volatile, so that the compiler cannot fold the calls (83-C). */
    volatile long input = 38;
    long result = fib(input);
    double elapsed = now_ms() - start;
    printf("%ld\n", result);
    fprintf(stderr, "%.6f\n", elapsed);
    return 0;
}
