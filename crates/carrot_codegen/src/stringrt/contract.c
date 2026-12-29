#include <stdint.h>
#include <stdlib.h>
#include <string.h>
#include <assert.h>
typedef size_t U;
typedef struct {void *p; U n,cap;} Text;
extern _Bool utf8(const void*,U) __asm__("carrot.sso.valid_utf8");
extern _Bool init(Text*,const void*,U,U) __asm__("carrot.sso.init");
extern U len(Text*) __asm__("carrot.sso.len");
extern U cap(Text*) __asm__("carrot.sso.cap");
extern _Bool small(Text*) __asm__("carrot.sso.small");
extern char *data(Text*) __asm__("carrot.sso.data");
extern int reserve(Text*,U,void*,void*,void*,U) __asm__("carrot.sso.reserve");
extern void setlen(Text*,U,U) __asm__("carrot.sso.setlen");
extern void shrink(Text*,void*,void*) __asm__("carrot.sso.shrink");
extern void promote(Text*,void*) __asm__("carrot.sso.promote");
static void *alloc(U n,void*s,U l){(void)s;(void)l;return malloc(n);}
static void *resize(void*p,U n,void*s,U l){(void)s;(void)l;return realloc(p,n);}
static void *refuse(U n,void*s,U l){(void)n;(void)s;(void)l;return 0;}
int main(void){
 /* Bound every read by n. Each restricted UTF-8 lead is tested on both sides of its boundary. */
 assert(utf8(NULL,0) && utf8("\0A",2));
 const unsigned char valid[][4] = {{0xc2,0x80},{0xdf,0xbf},{0xe0,0xa0,0x80},{0xed,0x9f,0xbf},
                                   {0xef,0xbf,0xbd},{0xf0,0x90,0x80,0x80},{0xf4,0x8f,0xbf,0xbf}};
 const unsigned char lengths[] = {2,2,3,3,3,4,4};
 for(U i=0;i<sizeof lengths;i++){
  assert(utf8(valid[i],lengths[i]));
  for(U cut=1;cut<lengths[i];cut++)assert(!utf8(valid[i],cut));
 }
 const unsigned char invalid[][4] = {{0x80},{0xc0,0x80},{0xe0,0x9f,0xbf},{0xed,0xa0,0x80},
                                     {0xf0,0x8f,0xbf,0xbf},{0xf4,0x90,0x80,0x80},{0xf5,0x80,0x80,0x80}};
 for(U i=0;i<sizeof invalid/sizeof invalid[0];i++)assert(!utf8(invalid[i],4));
 const U N=sizeof(Text)-1;char src[100];for(U i=0;i<sizeof src;i++)src[i]=(char)(i*13);
 for(U n=0;n<=N;n++)for(U c=n;c<=N;c++){
  Text t;assert(init(&t,src,n,c));assert(small(&t));assert(len(&t)==n&&cap(&t)==c);assert(data(&t)==(char*)&t&&!memcmp(data(&t),src,n));
  Text moved=t;assert(data(&moved)!=(char*)&t&&!memcmp(data(&moved),src,n));
  assert(reserve(&t,N+4,refuse,resize,0,0)==2 && small(&t) && len(&t)==n && cap(&t)==c);
  assert(reserve(&t,(U)-1,alloc,resize,0,0)==1 && len(&t)==n);assert(reserve(&t,87,alloc,resize,0,0)==0&&!small(&t)&&cap(&t)>=87);
  assert(!memcmp(data(&t),src,n));shrink(&t,free,resize);assert(small(&t)&&cap(&t)==n && len(&t)==n);assert(!memcmp(data(&t),src,n));
  promote(&t,alloc);assert(!small(&t)&&cap(&t)==n&&len(&t)==n);if(n)assert(!memcmp(data(&t),src,n));free(t.p);
  assert(reserve(&moved,N,alloc,resize,0,0)==0);memcpy(data(&moved),src,N);setlen(&moved,N,N);
  assert(cap(&moved)==N&&len(&moved)==N&&!memcmp(data(&moved),src,N));
 }
}
