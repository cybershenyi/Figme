#import <Cocoa/Cocoa.h>
#import <objc/runtime.h>

// Only handle the inactive window's first drag. Active-window clicks still go to egui.
@interface FigmeFileHandle : NSView<NSDraggingSource>
@property(nonatomic,strong) NSURL *file;
@property(nonatomic,strong) NSImage *icon;
@property(nonatomic) NSPoint start;
@property(nonatomic) BOOL armed;
@property(nonatomic) NSUInteger imageLength;
@end
@implementation FigmeFileHandle
- (NSView *)hitTest:(NSPoint)p {
    return self.window.isKeyWindow ? nil : [super hitTest:p];
}
- (BOOL)acceptsFirstMouse:(NSEvent *)event {return YES;}
- (BOOL)shouldDelayWindowOrderingForEvent:(NSEvent *)event {return YES;}
- (void)mouseDown:(NSEvent *)event {
    [NSApp preventWindowOrdering];
    self.start=event.locationInWindow;
    self.armed=YES;
}
- (void)mouseUp:(NSEvent *)event {self.armed=NO;}
- (void)mouseDragged:(NSEvent *)event {
    NSPoint p=event.locationInWindow;
    if (!self.armed || hypot(p.x-self.start.x,p.y-self.start.y)<5) return;
    self.armed=NO;
    NSDraggingItem *item=[[NSDraggingItem alloc] initWithPasteboardWriter:self.file];
    NSPoint q=[self convertPoint:p fromView:nil];
    NSSize s=self.icon.size;
    [item setDraggingFrame:NSMakeRect(q.x-s.width/2,q.y-s.height/2,s.width,s.height) contents:self.icon];
    NSDraggingSession *session=[self beginDraggingSessionWithItems:@[item] event:event source:self];
    session.animatesToStartingPositionsOnCancelOrFail=NO;
}
- (NSDragOperation)draggingSession:(NSDraggingSession *)session sourceOperationMaskForDraggingContext:(NSDraggingContext)context {
    return context==NSDraggingContextWithinApplication ? NSDragOperationNone : NSDragOperationCopy;
}
@end
void figme_handle(void *ptr,NSUInteger i,const float *r,const char *path,const void *bytes,NSUInteger len) {
    if (![NSThread isMainThread]) return;
    NSView *v=(__bridge NSView *)ptr;
    static char key;
    NSMutableArray *list=objc_getAssociatedObject(v,&key);
    if(!r){
        while(list.count>i){[list.lastObject removeFromSuperview];[list removeLastObject];}
        return;
    }
    if(!list){list=[NSMutableArray array];objc_setAssociatedObject(v,&key,list,OBJC_ASSOCIATION_RETAIN_NONATOMIC);}
    if(i==list.count){
        FigmeFileHandle *h=[[FigmeFileHandle alloc] initWithFrame:NSZeroRect];
        [v addSubview:h];[list addObject:h];
    }
    FigmeFileHandle *h=list[i];
    NSRect f=NSMakeRect(r[0],v.isFlipped?r[1]:NSHeight(v.bounds)-r[3],r[2]-r[0],r[3]-r[1]);
    if(!NSEqualRects(h.frame,f))h.frame=f;
    NSURL *file=[NSURL fileURLWithPath:[NSString stringWithUTF8String:path]];
    if(![file isEqual:h.file] || (len && h.imageLength!=len)){
        h.file=file;
        h.icon=[[NSImage alloc] initWithData:[NSData dataWithBytes:bytes length:len]] ?: [NSWorkspace.sharedWorkspace iconForFile:file.path];
        h.imageLength=len;
    }
}
