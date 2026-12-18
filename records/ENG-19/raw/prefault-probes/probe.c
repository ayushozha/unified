// ENG-19 prefault probe: map host pages into a destination range, then measure
// map, prefault and first full sum separately. Usage: probe <MiB> <reps>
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
typedef struct{volatile const char*p;size_t from,to;size_t pg;int op;} job;
static void*touch(void*v){job*j=v;unsigned acc=0;
  if(j->op==0){for(size_t o=j->from;o<j->to;o+=j->pg)acc+=j->p[o];}
  else if(j->op==1){mlock((void*)(j->p+j->from),j->to-j->from);munlock((void*)(j->p+j->from),j->to-j->from);}
  else {madvise((void*)(j->p+j->from),j->to-j->from,MADV_WILLNEED);}
  return (void*)(uintptr_t)acc;}
static void par(char*p,size_t len,int threads,int op){pthread_t t[64];job js[64];size_t pg=16384;size_t per=(len/pg+threads-1)/threads*pg;
  for(int i=0;i<threads;i++){js[i]=(job){p,i*per,(i+1)*per>len?len:(i+1)*per,pg,op};pthread_create(&t[i],0,touch,&js[i]);}
  for(int i=0;i<threads;i++)pthread_join(t[i],0);}
static int cmp(const void*a,const void*b){double x=*(double*)a,y=*(double*)b;return x<y?-1:x>y;}
int main(int c,char**v){size_t len=(size_t)atoi(v[1])<<20;int reps=atoi(v[2]);
 double*host=mmap(0,len,PROT_READ|PROT_WRITE,MAP_PRIVATE|MAP_ANON,-1,0);for(size_t i=0;i<len/8;i++)host[i]=i%1024;
 char*dst=mmap(0,len,PROT_READ|PROT_WRITE,MAP_PRIVATE|MAP_ANON,-1,0);
 double expect=sum(host,len/8);
 // warm-destination memcpy baseline (same as wasmtime/V8 warm path)
 {double*r=malloc(reps*sizeof(double));char*w=mmap(0,len,PROT_READ|PROT_WRITE,MAP_PRIVATE|MAP_ANON,-1,0);memset(w,1,len);
  for(int k=0;k<reps;k++){double t0=now();memcpy(w,host,len);double s=sum((double*)w,len/8);r[k]=now()-t0;if(s!=expect)return 9;}
  qsort(r,reps,8,cmp);printf("%-28s total p50 %.3f ms\n","memcpy-warm+sum",r[reps/2]);munmap(w,len);}
 struct{const char*name;int copy;int op;int threads;}modes[]={
  {"cow none",1,-1,0},{"shared none",0,-1,0},
  {"cow touch x1",1,0,1},{"cow touch x4",1,0,4},{"cow touch x8",1,0,8},{"cow touch x12",1,0,12},
  {"shared touch x4",0,0,4},{"shared touch x8",0,0,8},{"shared touch x12",0,0,12},
  {"cow mlock x1",1,1,1},{"shared mlock x1",0,1,1},{"shared mlock x8",0,1,8},
  {"cow willneed x1",1,2,1},{"shared willneed x1",0,2,1},{"shared willneed x8",0,2,8}};
 int nm=sizeof modes/sizeof modes[0];
 for(int m=0;m<nm;m++){double*tot=malloc(reps*8),*mp=malloc(reps*8),*pf=malloc(reps*8),*fs=malloc(reps*8);
  for(int k=0;k<reps;k++){mach_vm_address_t a=(mach_vm_address_t)dst;vm_prot_t cp,mx;
   double t0=now();
   kern_return_t kr=mach_vm_remap(mach_task_self(),&a,len,0,VM_FLAGS_FIXED|VM_FLAGS_OVERWRITE,mach_task_self(),(mach_vm_address_t)host,modes[m].copy,&cp,&mx,VM_INHERIT_NONE);
   if(kr)return 2; double t1=now();
   if(modes[m].op>=0)par(dst,len,modes[m].threads,modes[m].op);
   double t2=now();double s=sum((double*)dst,len/8);double t3=now();if(s!=expect)return 3;
   tot[k]=t3-t0;mp[k]=t1-t0;pf[k]=t2-t1;fs[k]=t3-t2;}
  qsort(tot,reps,8,cmp);qsort(mp,reps,8,cmp);qsort(pf,reps,8,cmp);qsort(fs,reps,8,cmp);
  printf("%-28s total p50 %.3f  (map %.3f prefault %.3f sum %.3f)\n",modes[m].name,tot[reps/2],mp[reps/2],pf[reps/2],fs[reps/2]);}
 // superpage attempts
 mach_vm_address_t sp=0;kern_return_t k1=mach_vm_allocate(mach_task_self(),&sp,2<<20,VM_FLAGS_ANYWHERE|VM_FLAGS_SUPERPAGE_SIZE_2MB);
 mach_vm_address_t sp2=0;kern_return_t k2=mach_vm_allocate(mach_task_self(),&sp2,2<<20,VM_FLAGS_ANYWHERE|VM_FLAGS_SUPERPAGE_SIZE_ANY);
 mach_vm_address_t a3=(mach_vm_address_t)dst;vm_prot_t cp,mx;kern_return_t k3=mach_vm_remap(mach_task_self(),&a3,len,0,VM_FLAGS_FIXED|VM_FLAGS_OVERWRITE|VM_FLAGS_SUPERPAGE_SIZE_ANY,mach_task_self(),(mach_vm_address_t)host,1,&cp,&mx,VM_INHERIT_NONE);
 host_priv_t hp=MACH_PORT_NULL;kern_return_t k4=host_get_host_priv_port(mach_host_self(),&hp);
 kern_return_t k5=mach_vm_wire(mach_host_self(),mach_task_self(),(mach_vm_address_t)dst,len,VM_PROT_READ);
 printf("superpage 2MB alloc kr=%d (%s)\nsuperpage ANY alloc kr=%d (%s)\nremap+SUPERPAGE kr=%d (%s)\nhost_priv kr=%d (%s)\nmach_vm_wire(host) kr=%d (%s)\n",
  k1,mach_error_string(k1),k2,mach_error_string(k2),k3,mach_error_string(k3),k4,mach_error_string(k4),k5,mach_error_string(k5));
}
