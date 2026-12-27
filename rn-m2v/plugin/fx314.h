// SPDX-License-Identifier: BSD-3-Clause
#pragma once
#include "rn_m2v.h"
struct RNFXVKDevice;
extern int rn_m2v_fx_device(rn_m2v_device *, struct RNFXVKDevice *);
#ifdef __OBJC__
#import <Foundation/Foundation.h>
extern BOOL RNM2VFXClient(void);
extern BOOL RNM2VFXAttach(id device, id owner);
extern BOOL RNM2VFXActive(id device);
extern BOOL RNM2VFXSubmit(id commands);
extern id RNM2VFXNewQueue(id device, NSUInteger count) NS_RETURNS_RETAINED;
#endif
