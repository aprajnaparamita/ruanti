// Prints srp_vectors.txt. The numbers come from Luanti's own srp.cpp, sha1.cpp and base64.cpp:
// compile this file together with them, lib/gmp/mini-gmp.c and lib/sha256/sha256.c, with -Isrc,
// -Ilib/gmp and -Ilib/sha256, and with a stub config.h (USE_SYSTEM_GMP 0) and a stub porting.h
// (only secure_rand_fill_buf) earlier in the include path than src.
#include <cstdio>
#include <cstdint>
#include <cstring>
#include <string>
#include <cstdlib>
#include "porting.h"
#include "util/srp.h"
#define IN_HASHING_CPP
#include "util/sha1.h"
#include "util/base64.h"
static uint64_t st = 0x1234567;
bool porting::secure_rand_fill_buf(void *b, size_t n){ auto p=(unsigned char*)b; for(size_t i=0;i<n;i++){ st^=st<<13; st^=st>>7; st^=st<<17; p[i]=st>>32;} return true; }
static void hx(const char*k,const void*d,size_t n){ printf("%s=",k); for(size_t i=0;i<n;i++)printf("%02x",((unsigned char*)d)[i]); printf("\n"); }
static std::string lower(std::string s){ for(char&c:s) if((unsigned char)c<0x80) c=tolower(c); return s; }
// want: 0 = any, 1 = short A, 2 = short B, 3 = short verifier (leading zero bytes stripped)
static bool one(const std::string&name,const std::string&pw,int want,size_t saltlen){
  unsigned char a[32],b[32]; porting::secure_rand_fill_buf(a,32); porting::secure_rand_fill_buf(b,32);
  unsigned char *salt=nullptr,*v=nullptr; size_t ls=0,lv=0;
  if(saltlen!=16){ salt=(unsigned char*)malloc(saltlen+1); porting::secure_rand_fill_buf(salt,saltlen); ls=saltlen; }
  srp_create_salted_verification_key(SRP_SHA256,SRP_NG_2048,lower(name).c_str(),(const unsigned char*)pw.data(),pw.size(),&salt,&ls,&v,&lv,0,0);
  SRPUser*u=srp_user_new(SRP_SHA256,SRP_NG_2048,name.c_str(),lower(name).c_str(),(const unsigned char*)pw.data(),pw.size(),0,0);
  unsigned char*A;size_t lA; srp_user_start_authentication(u,0,a,32,&A,&lA);
  unsigned char*B;size_t lB; SRPVerifier*ver=srp_verifier_new(SRP_SHA256,SRP_NG_2048,name.c_str(),salt,ls,v,lv,A,lA,b,32,&B,&lB,0,0);
  if((want==1&&lA==256)||(want==2&&lB==256)||(want==3&&lv==256)) { return false; }
  unsigned char*M;size_t lM; srp_user_process_challenge(u,salt,ls,B,lB,&M,&lM);
  unsigned char*H=0; srp_verifier_verify_session(ver,M,&H); if(!H){fprintf(stderr,"auth failed\n");exit(1);}
  printf("[srp]\nname=%s\n",name.c_str()); hx("password",pw.data(),pw.size()); hx("salt",salt,ls); hx("a",a,32); hx("b",b,32);
  hx("verifier",v,lv); hx("A",A,lA); hx("B",B,lB); hx("M",M,lM); hx("K",srp_user_get_session_key(u,0),32); hx("HAMK",H,32);
  return true;
}
static void legacy(const std::string&n,const std::string&p){ // body of translate_password()
  std::string r; if(p.length()!=0){ SHA1 s; std::string t=n+p; s.addBytes(t); r=base64_encode(s.getDigest()); }
  printf("[legacy]\nname=%s\n",n.c_str()); hx("password",p.data(),p.size()); printf("hash=%s\n",r.c_str()); }
int main(){
  one("alice","secret",0,16); one("MixedCase_Name-1","Pa ss:w\xc3\xb6rd",0,16); one("bob","",0,16);
  one("Zed",std::string(300,'x'),0,16); one("singleplayer","p",0,1); one("saltless","p",0,0); one("LongSalt","p",0,64);
  for(int w=1;w<=3;w++) while(!one("Carol","hunter2",w,16)){}
  legacy("alice","secret"); legacy("MixedCase_Name-1","Pa ss:w\xc3\xb6rd"); legacy("bob",""); legacy("Zed",std::string(300,'x'));
}
