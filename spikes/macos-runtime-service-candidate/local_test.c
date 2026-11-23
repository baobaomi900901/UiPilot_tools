#include <stdbool.h>
extern bool uipilot_check_fixed_package(void);
int main(void) {
    return uipilot_check_fixed_package() ? 0 : 1;
}
