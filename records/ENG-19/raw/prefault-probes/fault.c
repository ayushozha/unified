#include <mach/mach.h>
#include <mach/mach_vm.h>
#include <sys/mman.h>
#include <stdio.h>
#include <string.h>
#include <time.h>
#include <stdint.h>
static double now(){struct timespec t;clock_gettime(CLOCK_MONOTONIC,&t);return t.tv_sec*1e3+t.tv_nsec/1e6;}
static double sum(double*p,size_t n){double a[8]={0};for(size_t i=0;i<n;i+=8)for(int j=0;j<8;j++)a[j]+=p[i+j];double s=0;for(int j=0;j<8;j++)s+=a[j];return s;}
int main(){size_t len=64<<20;
 double*host=mmap(0,len,PROT_READ|PROT_WRITE,MAP_PRIVATE|MAP_ANON,-1,0);for(size_t i=0;i<len/8;i++)host[i]=i%1024;
 char*dst=mmap(0,len,PROT_READ|PROT_WRITE,MAP_PRIVATE|MAP_ANON,-1,0);
 const char*modes[]={"none","mlock","willneed","copyFALSE-willneed","copyFALSE-mlock"};
 for(int m=0;m<5;m++){for(int rep=0;rep<3;rep++){
  mach_vm_address_t a=(mach_vm_address_t)dst;vm_prot_t c,mx;
  int copy = m<3;
  double t0=now();
  kern_return_t kr=mach_vm_remap(mach_task_self(),&a,len,0,VM_FLAGS_FIXED|VM_FLAGS_OVERWRITE,mach_task_self(),(mach_vm_address_t)host,copy,&c,&mx,VM_INHERIT_NONE);
  double t1=now();
  if(m==1||m==4){mlock(dst,len);munlock(dst,len);} if(m==2||m==3) madvise(dst,len,MADV_WILLNEED);
  double t2=now(); double s=sum((double*)dst,len/8); double t3=now(); double s2=sum((double*)dst,len/8); double t4=now();
  printf("%-16s kr=%d remap %.3f prefault %.3f firstsum %.3f warmsum %.3f ms (%g)\n",modes[m],kr,t1-t0,t2-t1,t3-t2,t4-t3,s-s2);
 }}
 // memcpy into a fresh (cold) region and warm region
 for(int rep=0;rep<3;rep++){char*d2=mmap(0,len,PROT_READ|PROT_WRITE,MAP_PRIVATE|MAP_ANON,-1,0);double t0=now();memcpy(d2,host,len);double t1=now();memcpy(d2,host,len);double t2=now();printf("memcpy cold %.3f warm %.3f ms\n",t1-t0,t2-t1);munmap(d2,len);}
}
