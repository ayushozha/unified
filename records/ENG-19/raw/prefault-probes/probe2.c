// ENG-19 overlap probe: host threads touch one byte per 16 KiB page (interleaved from the
// start) while the main thread already runs the first full pass. Usage: probe2 <MiB> <reps>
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
typedef struct{volatile const char*p;size_t pages,first,step;} job;
static void*touch(void*v){job*j=v;unsigned acc=0;for(size_t i=j->first;i<j->pages;i+=j->step)acc+=j->p[i*16384];return (void*)(uintptr_t)acc;}
static int cmp(const void*a,const void*b){double x=*(double*)a,y=*(double*)b;return x<y?-1:x>y;}
int main(int c,char**v){size_t len=(size_t)atoi(v[1])<<20;int reps=atoi(v[2]);size_t pages=len/16384;
 double*host=mmap(0,len,PROT_READ|PROT_WRITE,MAP_PRIVATE|MAP_ANON,-1,0);for(size_t i=0;i<len/8;i++)host[i]=i%1024;
 char*dst=mmap(0,len,PROT_READ|PROT_WRITE,MAP_PRIVATE|MAP_ANON,-1,0);double expect=sum(host,len/8);
 double*r=malloc(reps*8);
 {char*w=mmap(0,len,PROT_READ|PROT_WRITE,MAP_PRIVATE|MAP_ANON,-1,0);memset(w,1,len);
  for(int k=0;k<reps;k++){double t0=now();memcpy(w,host,len);double s=sum((double*)w,len/8);r[k]=now()-t0;if(s!=expect)return 9;}
  qsort(r,reps,8,cmp);printf("%5zu MiB %-22s p50 %.3f ms\n",len>>20,"memcpy-warm+sum",r[reps/2]);munmap(w,len);}
 int ts[]={0,1,2,3,4,6,8};int sync_[]={0,0,0,0,0,0,0};
 for(int mode=0;mode<2;mode++)for(int ti=0;ti<7;ti++){int T=ts[ti];if(mode==1&&T==0)continue;
  double*mp=malloc(reps*8);
  for(int k=0;k<reps;k++){mach_vm_address_t a=(mach_vm_address_t)dst;vm_prot_t cp,mx;double t0=now();
   if(mach_vm_remap(mach_task_self(),&a,len,0,VM_FLAGS_FIXED|VM_FLAGS_OVERWRITE,mach_task_self(),(mach_vm_address_t)host,1,&cp,&mx,VM_INHERIT_NONE))return 2;
   double t1=now();pthread_t th[16];job js[16];
   for(int i=0;i<T;i++){js[i]=(job){dst,pages,i,T};pthread_create(&th[i],0,touch,&js[i]);}
   if(mode==1)for(int i=0;i<T;i++)pthread_join(th[i],0);
   double s=sum((double*)dst,len/8);
   double t2=now();
   if(mode==0)for(int i=0;i<T;i++)pthread_join(th[i],0);
   if(s!=expect)return 3;r[k]=t2-t0;mp[k]=t1-t0;}
  qsort(r,reps,8,cmp);qsort(mp,reps,8,cmp);
  printf("%5zu MiB %s x%-2d          p50 %.3f ms (map %.3f)\n",len>>20,mode?"sync-touch   ":"overlap-touch",T,r[reps/2],mp[reps/2]);}
}
