// Only the private test executable includes these file-local functions.
#import "../identity.m"
#include <assert.h>
#include <sys/mman.h>

int main(void) {
    @autoreleasepool {
        NSURL *host=localHostURL();
        NSURL *resources=[host URLByAppendingPathComponent:@"Contents/Resources"];
        NSURL *sentinel=[resources URLByAppendingPathComponent:@"sentinel"];
        NSData *(^stamp)(void)=^{ return localTreeStamp(host); };
        NSArray *(^validate)(void)=^{
            return localStaticPair(host,@UIPILOT_RUNTIME_HOST,@UIPILOT_RUNTIME_SERVICE,UIPILOT_RUNTIME_BUNDLE);
        };
        NSArray *first=validate();
        assert(first && first==validate());
        assert(!localStaticPair(host,@"other",@UIPILOT_RUNTIME_SERVICE,UIPILOT_RUNTIME_BUNDLE));
        assert(!localStaticPair(host,@UIPILOT_RUNTIME_HOST,@UIPILOT_RUNTIME_SERVICE,@"other"));

        int fd=open(sentinel.fileSystemRepresentation,O_RDWR|O_NOFOLLOW);
        assert(fd>=0);
        char *page=mmap(NULL,1,PROT_WRITE|PROT_READ,MAP_SHARED,fd,0);
        assert(page!=MAP_FAILED);
        NSData *before=stamp();
        struct stat old, current;
        assert(before && fstat(fd,&old)==0);
        page[0]^=1;
        assert(fstat(fd,&current)==0);
        BOOL sameTimes=!memcmp(&old.st_mtimespec,&current.st_mtimespec,sizeof(struct timespec)) &&
                       !memcmp(&old.st_ctimespec,&current.st_ctimespec,sizeof(struct timespec));
        assert(![before isEqual:stamp()]);
        assert(!validate());
        printf("unflushedMutationRejected=true timestampsUnchanged=%s\n",sameTimes?"true":"false");
        page[0]^=1;
        assert(msync(page,1,MS_SYNC)==0 && munmap(page,1)==0);
        close(fd);
        assert(validate());

        const size_t length = (16 << 20) + 19;
        NSURL *large = [resources URLByAppendingPathComponent:[NSString stringWithFormat:@"range-%zu", length]];
        fd = open(large.fileSystemRepresentation, O_RDWR|O_NOFOLLOW);
        assert(fd >= 0);
        page = mmap(NULL,length,PROT_WRITE|PROT_READ,MAP_SHARED,fd,0);
        assert(page != MAP_FAILED);
        for (unsigned i = 0; i < 4; ++i) {
            size_t ends[] = {length*i/4, length*(i+1)/4-1};
            for (unsigned j = 0; j < 2; ++j) {
                before = stamp();
                assert(before && validate());
                page[ends[j]] ^= 1;
                assert(![before isEqual:stamp()] && !validate());
                page[ends[j]] ^= 1;
            }
        }
        unsigned char digest[CC_SHA256_DIGEST_LENGTH];
        assert(!hashRange(fd,length-1,length+1,[NSMutableData dataWithLength:32],digest));
        assert(munmap(page,length)==0);
        close(fd);
        assert(validate());
        puts("fourRangeStartEndMutationsRejected=true shortReadRejected=true");

        NSURL *link=[resources URLByAppendingPathComponent:@"link"];
        before=stamp();
        assert(symlink("sentinel",link.fileSystemRepresentation)==0);
        NSData *added=stamp();
        assert(added && ![before isEqual:added]);
        assert(unlink(link.fileSystemRepresentation)==0);
        assert(symlink("another",link.fileSystemRepresentation)==0);
        assert(![added isEqual:stamp()]);
        assert(unlink(link.fileSystemRepresentation)==0);

        NSArray *restored=validate();
        assert(restored);
        assert(chmod(sentinel.fileSystemRepresentation,0600)==0);
        NSArray *changed=validate();
        assert(changed && changed!=restored && changed==validate());
        puts("warmReuse=true symlinkChangesDetected=true metadataRevalidated=true");
    }
}
