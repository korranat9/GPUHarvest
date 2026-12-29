// One process per assignment. Closing its input pipe requests a clean drain.
#include <cuda_runtime.h>
#include <poll.h>
#include <chrono>
#include <cstdio>
#include <cstring>
#include <vector>

#define CHECK(call) do {                                                     \
    cudaError_t rc = (call);                                                 \
    if (rc != cudaSuccess) {                                                 \
        std::fprintf(stderr, "CUDA error: %s\n", cudaGetErrorString(rc));      \
        return 2;                                                            \
    }                                                                        \
} while (false)

constexpr unsigned side = 512;
constexpr unsigned count = side * side;

__global__ void affine(unsigned *output, unsigned step) {
    unsigned i = blockIdx.x * blockDim.x + threadIdx.x;
    output[i] = i * 3 + step;
}

__global__ void transpose(unsigned *output, unsigned step) {
    unsigned i = blockIdx.x * blockDim.x + threadIdx.x;
    output[(i % side) * side + i / side] = i + step;
}

int main(int argc, char **argv) {
    if (argc != 2) return 1;
    bool matrix = std::strcmp(argv[1], "transpose") == 0;
    if (!matrix && std::strcmp(argv[1], "affine") != 0) return 1;

    using Clock = std::chrono::steady_clock;
    auto deadline = Clock::now() + std::chrono::seconds(8);
    int devices = 0;
    CHECK(cudaGetDeviceCount(&devices));
    if (devices != 1) return 3;
    CHECK(cudaSetDevice(0));
    std::vector<unsigned> host(count);
    unsigned *output = nullptr;
    CHECK(cudaMalloc(&output, count * sizeof(unsigned)));

    cudaEvent_t start, stop;
    CHECK(cudaEventCreate(&start));
    CHECK(cudaEventCreate(&stop));
    double elapsed_us = 0;
    pollfd input{0, POLLIN, 0};
    unsigned batches = 0;
    while (Clock::now() < deadline) {
        // The parent verifies both CUDA placements before sending a start byte.
        int ready = poll(&input, 1, 200);
        if (ready < 0) return 4;
        if (input.revents & POLLHUP) break;
        if (batches == 0) {
            if (!ready) continue;
            if (std::getchar() != 'G') return 4;
        } else if (ready) {
            return 4;
        }

        ++batches;
        CHECK(cudaEventRecord(start));
        if (matrix) {
            transpose<<<count / 256, 256>>>(output, batches);
        } else {
            affine<<<count / 256, 256>>>(output, batches);
        }
        CHECK(cudaGetLastError());
        CHECK(cudaEventRecord(stop));
        CHECK(cudaMemcpy(host.data(), output, count * sizeof(unsigned), cudaMemcpyDeviceToHost));
        float ms = 0;
        CHECK(cudaEventElapsedTime(&ms, start, stop));
        elapsed_us += 1000.0 * ms;
        for (unsigned i = 0; i < count; ++i) {
            unsigned expected = matrix ? (i % side) * side + i / side : i * 3;
            if (host[i] != expected + batches) return 5;
        }
    }
    CHECK(cudaEventDestroy(start));
    CHECK(cudaEventDestroy(stop));
    CHECK(cudaFree(output));
    if (!batches || !(input.revents & POLLHUP)) return 6;
    std::printf("%u %.6f\n", batches, elapsed_us / batches);
}
