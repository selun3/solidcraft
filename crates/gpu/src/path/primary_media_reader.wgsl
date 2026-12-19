    if !initialize_certified_reference(u32(direction_and_leaf.w),&media,&medium_count,wavelength) {
        return medium_failure(radiance,coverage,pixel,0u,4u);
    }
