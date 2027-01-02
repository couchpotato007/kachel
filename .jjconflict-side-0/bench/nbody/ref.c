/* The n-body problem, the C reference of bench/nbody/main.kl: the same bodies, steps, operations and order.
 * The run is timed inside the program (its time goes to stderr in milliseconds), as the Kachel run is. */
#include <math.h>
#include <stdio.h>
#include <time.h>

#define BODIES 5

static double now_ms(void)
{
    struct timespec ts;
    clock_gettime(CLOCK_MONOTONIC, &ts);
    return (double)ts.tv_sec * 1e3 + (double)ts.tv_nsec / 1e6;
}

int main(void)
{
    double start = now_ms();
    const double pi = 3.141592653589793;
    const double solar = 4.0 * pi * pi;
    const double dpy = 365.24;
    const double dt = 0.01;
    /* The step count is read through a volatile, so that the compiler cannot fold the loop (83-C). */
    volatile long steps_input = 1000000;
    const long steps = steps_input;
    double x[BODIES] = {0.0, 4.84143144246472090, 8.34336671824457987, 12.8943695621391310, 15.3796971148509165};
    double y[BODIES] = {0.0, -1.16032004402742839, 4.12479856412430479, -15.1111514016986312, -25.9193146099879641};
    double z[BODIES] = {0.0, -1.03622044471123109e-01, -4.03523417114321381e-01, -2.23307578892655734e-01, 1.79258772950371181e-01};
    double vx[BODIES] = {0.0, 1.66007664274403694e-03 * dpy, -2.76742510726862411e-03 * dpy, 2.96460137564761618e-03 * dpy, 2.68067772490389322e-03 * dpy};
    double vy[BODIES] = {0.0, 7.69901118419740425e-03 * dpy, 4.99852801234917238e-03 * dpy, 2.37847173959480950e-03 * dpy, 1.62824170038242295e-03 * dpy};
    double vz[BODIES] = {0.0, -6.90460016972063023e-05 * dpy, 2.30417297573763929e-05 * dpy, -2.96589568540237556e-05 * dpy, -9.51592254519715870e-05 * dpy};
    const double m[BODIES] = {solar, 9.54791938424326609e-04 * solar, 2.85885980666130812e-04 * solar, 4.36624404335156298e-05 * solar, 5.15138902046611451e-05 * solar};

    double px = 0.0;
    double py = 0.0;
    double pz = 0.0;
    for (int i = 0; i < BODIES; i++) {
        px = px + vx[i] * m[i];
        py = py + vy[i] * m[i];
        pz = pz + vz[i] * m[i];
    }
    vx[0] = -px / solar;
    vy[0] = -py / solar;
    vz[0] = -pz / solar;

    for (long step = 0; step < steps; step++) {
        for (int i = 0; i < BODIES; i++) {
            for (int j = i + 1; j < BODIES; j++) {
                double dx = x[i] - x[j];
                double dy = y[i] - y[j];
                double dz = z[i] - z[j];
                double d2 = dx * dx + dy * dy + dz * dz;
                double mag = dt / (d2 * sqrt(d2));
                vx[i] = vx[i] - dx * m[j] * mag;
                vy[i] = vy[i] - dy * m[j] * mag;
                vz[i] = vz[i] - dz * m[j] * mag;
                vx[j] = vx[j] + dx * m[i] * mag;
                vy[j] = vy[j] + dy * m[i] * mag;
                vz[j] = vz[j] + dz * m[i] * mag;
            }
        }
        for (int i = 0; i < BODIES; i++) {
            x[i] = x[i] + dt * vx[i];
            y[i] = y[i] + dt * vy[i];
            z[i] = z[i] + dt * vz[i];
        }
    }

    double energy = 0.0;
    for (int i = 0; i < BODIES; i++) {
        energy = energy + 0.5 * m[i] * (vx[i] * vx[i] + vy[i] * vy[i] + vz[i] * vz[i]);
        for (int j = i + 1; j < BODIES; j++) {
            double dx = x[i] - x[j];
            double dy = y[i] - y[j];
            double dz = z[i] - z[j];
            energy = energy - m[i] * m[j] / sqrt(dx * dx + dy * dy + dz * dz);
        }
    }
    long result = (long)(energy * 1000000000.0);
    double elapsed = now_ms() - start;
    printf("%ld\n", result);
    fprintf(stderr, "%.6f\n", elapsed);
    return 0;
}
