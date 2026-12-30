// A small owner workload with a verifiable result. Run on one visible GPU.
#include <cuda_runtime.h>
#include <cstdio>
#include <cstdlib>
#include <unistd.h>

#define CHECK(op) do { if ((op) != cudaSuccess) return EXIT_FAILURE; } while (0)

__global__ void compute(unsigned *out) {
    unsigned i = blockIdx.x * blockDim.x + threadIdx.x;
    out[i] = i * i + 7;
}

int main() {
    constexpr unsigned count = 4096;
    unsigned *device;
    unsigned host[count];
    CHECK(cudaMalloc(&device, sizeof(host)));
    for (int run = 0; run < 80; ++run) {
        compute<<<16, 256>>>(device);
        CHECK(cudaMemcpy(host, device, sizeof(host), cudaMemcpyDeviceToHost));
        for (unsigned i = 0; i < count; ++i)
            if (host[i] != i * i + 7) return EXIT_FAILURE;
        if (run == 0) { puts("owner ready"); fflush(stdout); }
        usleep(50000);
    }
    CHECK(cudaFree(device));
    puts("80 verified batches");
}
