// ENG-19 probe 3: round-robin (mode order rotates every rep) so machine drift hits every mode.
// Modes: warm memcpy + sum; lazy map + sum; map + background touch xT overlapped with the sum;
// shared map + background MADV_WILLNEED overlapped. Usage: probe3 <MiB> <reps>
#include <mach/mach.h>
#include <mach/mach_vm.h>
#include <sys/mman.h>
#include <pthread.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>
static double now(){struct timespec t;clock_gettime(CLOCK_MONOTONIC,&t);return t.tv_sec*1e3+t.tv_nsec/1e6;}
static double sum(const double*p,size_t n){double a[8]={0};for(size_t i=0;i<n;i+=8)for(int j=0;j<8;j++)a[j]+=p[i+j];double s=0;for(int j=0;j<8;j++)s+=a[j];return s;}
typedef struct{volatile const char*p;size_t pages,first,step,len;int willneed;} job;
static void*touch(void*v){job*j=v;unsigned acc=0;if(j->willneed){madvise((void*)j->p,j->len,MADV_WILLNEED);return 0;}
 for(size_t i=j->first;i<j->pages;i+=j->step)acc+=j->p[i*16384];return (void*)(uintptr_t)acc;}
static int cmp(const void*a,const void*b){double x=*(double*)a,y=*(double*)b;return x<y?-1:x>y;}
#define NM 7
const char*names[NM]={"memcpy-warm+sum","cow lazy","cow overlap x4","cow overlap x6","cow overlap x8","shared overlap x8","shared willneed-bg"};
int main(int c,char**v){size_t len=(size_t)atoi(v[1])<<20;int reps=atoi(v[2]);size_t pages=len/16384;
 double*host=mmap(0,len,PROT_READ|PROT_WRITE,MAP_PRIVATE|MAP_ANON,-1,0);for(size_t i=0;i<len/8;i++)host[i]=i%1024;
 char*dst=mmap(0,len,PROT_READ|PROT_WRITE,MAP_PRIVATE|MAP_ANON,-1,0);char*w=mmap(0,len,PROT_READ|PROT_WRITE,MAP_PRIVATE|MAP_ANON,-1,0);memset(w,1,len);
 double expect=sum(host,len/8);double r[NM][256];
 for(int k=0;k<reps;k++)for(int q=0;q<NM;q++){int m=(q+k)%NM;double t0=now(),s;
  if(m==0){memcpy(w,host,len);s=sum((double*)w,len/8);}
  else{int copy=m<5;int T=m==2?4:m==3?6:(m==4||m==5)?8:m==6?1:0;
   mach_vm_address_t a=(mach_vm_address_t)dst;vm_prot_t cp,mx;
   if(mach_vm_remap(mach_task_self(),&a,len,0,VM_FLAGS_FIXED|VM_FLAGS_OVERWRITE,mach_task_self(),(mach_vm_address_t)host,copy,&cp,&mx,VM_INHERIT_NONE))return 2;
   pthread_t th[16];job js[16];for(int i=0;i<T;i++){js[i]=(job){dst,pages,i,T,len,m==6};pthread_create(&th[i],0,touch,&js[i]);}
   s=sum((double*)dst,len/8);for(int i=0;i<T;i++)pthread_join(th[i],0);}
  r[m][k]=now()-t0;if(s!=expect)return 3;}
 for(int m=0;m<NM;m++){qsort(r[m],reps,8,cmp);printf("%5zu MiB %-20s p50 %8.3f  p95 %8.3f ms\n",len>>20,names[m],r[m][reps/2],r[m][(int)(reps*0.95)]);}
}
