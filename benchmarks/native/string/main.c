#include <stdio.h>
#include <stdlib.h>
#include <string.h>

int main(int argc, char **argv) {
    if (argc != 2) {
        return EXIT_FAILURE;
    }
    const long limit = strtol(argv[1], NULL, 10);
    size_t checksum = 0;
    for (long iteration = 0; iteration < limit; ++iteration) {
        const int value = (int)(iteration % 100000);
        char *record = malloc(24);
        if (record == NULL) {
            return EXIT_FAILURE;
        }
        const int length = snprintf(record, 24, "reading=%d;status=ok", value);
        if (length < 8 || length >= 24) {
            free(record);
            return EXIT_FAILURE;
        }

        const size_t payload_length = (size_t)(length - 8);
        unsigned char *payload = malloc(payload_length);
        if (payload == NULL) {
            free(record);
            return EXIT_FAILURE;
        }
        memcpy(payload, record + 8, payload_length);
        for (size_t index = 0; index < payload_length; ++index) {
            checksum = (checksum * 33 + payload[index]) % 1000003;
        }
        free(payload);
        free(record);
    }
    printf("%zu\n", checksum);
    return EXIT_SUCCESS;
}
