// Interface do núcleo em Rust (crates/mobile/src/capi.rs).
#ifndef MALHA_H
#define MALHA_H
#include <stdbool.h>
#include <stdint.h>

typedef struct malha_session malha_session;

malha_session *malha_start(const char *config, const char *dir, const char *device, char **error);
char *malha_send(const malha_session *s, const char *json);
char *malha_next(const malha_session *s, uint32_t wait_ms);
void malha_stop(malha_session *s);
char *malha_derive(const char *name, const char *password, bool create, char **error);
void malha_free(char *s);
#endif
